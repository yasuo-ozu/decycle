//! A crate that uses `decycle` with the engine features off. The `wrap_types` engine has no feature
//! and always works, with traits of the module and announced traits alike.

/// Announced, so that a module can `#[decycle] use` it.
#[decycle::announce::announce(announce = ::decycle::announce, decycle::check(wrap_types))]
pub trait Size {
    fn size(&self) -> usize;
}

#[decycle::decycle(wrap_types)]
pub mod ast {
    #[decycle]
    use crate::Size;

    #[decycle]
    pub trait Eval {
        fn eval(&self) -> i64;
    }

    pub enum Expr {
        Lit(i64),
        Neg(Box<Term>),
    }

    pub struct Term(pub Box<Expr>);

    impl Eval for Expr
    where
        Term: Eval,
    {
        fn eval(&self) -> i64 {
            match self {
                Expr::Lit(n) => *n,
                Expr::Neg(t) => -t.eval(),
            }
        }
    }

    impl Eval for Term
    where
        Expr: Eval,
    {
        fn eval(&self) -> i64 {
            self.0.eval()
        }
    }

    impl Size for Expr
    where
        Term: Size,
    {
        fn size(&self) -> usize {
            match self {
                Expr::Lit(_) => 1,
                Expr::Neg(t) => t.size() + 1,
            }
        }
    }

    impl Size for Term
    where
        Expr: Size,
    {
        fn size(&self) -> usize {
            self.0.size()
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::ast::{Eval as _, Expr, Term};
    use crate::Size as _;

    #[test]
    fn wrap_types_runs() {
        let e = Expr::Neg(Box::new(Term(Box::new(Expr::Neg(Box::new(Term(Box::new(
            Expr::Lit(3),
        ))))))));
        assert_eq!(e.eval(), 3);
        assert_eq!(e.size(), 3);
    }

    #[test]
    fn wrap_types_api_runs() {
        let module: syn::ItemMod = syn::parse_quote! {
            mod m {
                #[decycle]
                pub trait Loop {
                    fn step(&self, n: u32) -> u32;
                }
                pub struct A;
                impl Loop for A where A: Loop {
                    fn step(&self, n: u32) -> u32 { n }
                }
            }
        };
        let out = decycle::wrap_types::process_module(module, &syn::parse_quote!(::decycle));
        assert!(out.to_string().contains("__DecycleBody"));
    }
}
