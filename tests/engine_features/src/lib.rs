//! A crate that uses `decycle` with the engine features off. The `wrap_types` engine has no feature
//! and always works, with traits of the module and announced traits alike. With the
//! `flatten_bounds` feature on, that engine works here too (`tree`).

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

/// Announced with a rule, for the `flatten_bounds` engine: `Vec<T>: Count` needs `T: Count`.
#[cfg(feature = "flatten_bounds")]
#[decycle::announce::announce(
    announce = ::decycle::announce,
    allow_std_prelude = true,
    meta = decycle::rules((Vec<$t:ty>) => { $t: Count })
)]
pub trait Count {
    fn count(&self) -> usize;
}

#[cfg(feature = "flatten_bounds")]
impl<T: Count> Count for Vec<T> {
    fn count(&self) -> usize {
        self.iter().map(Count::count).sum()
    }
}

/// The `flatten_bounds` engine, with its feature on: `Vec<Node>: Count` leads back to `Node`
/// through the rule of `Vec`, a cycle that the engine breaks.
#[cfg(feature = "flatten_bounds")]
#[decycle::decycle(flatten_bounds)]
pub mod tree {
    #[decycle]
    use crate::Count;

    pub struct Node(pub Vec<Node>);

    impl Count for Node
    where
        Vec<Node>: Count,
    {
        fn count(&self) -> usize {
            1 + self.0.count()
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::ast::{Eval as _, Expr, Term};
    use crate::Size as _;

    #[test]
    fn wrap_types_runs() {
        let e = Expr::Neg(Box::new(Term(Box::new(Expr::Neg(Box::new(Term(
            Box::new(Expr::Lit(3)),
        )))))));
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

    #[cfg(feature = "flatten_bounds")]
    #[test]
    fn flatten_bounds_runs() {
        use crate::tree::Node;
        use crate::Count as _;
        let tree = Node(vec![Node(vec![]), Node(vec![Node(vec![])])]);
        assert_eq!(tree.count(), 4);
    }

    #[cfg(feature = "flatten_bounds")]
    #[test]
    fn flatten_bounds_api_runs() {
        use decycle::analysis::{analyze_announced, PathKey};
        let module: syn::ItemMod = syn::parse_quote! {
            mod m {
                pub trait Loop {
                    fn step(&self, n: u32) -> u32;
                }
                pub struct A;
                impl Loop for A where A: Loop {
                    fn step(&self, n: u32) -> u32 { n }
                }
            }
        };
        let traits = [PathKey::new(syn::parse_quote!(Loop))].into();
        let items = &module.content.as_ref().unwrap().1;
        let graph = analyze_announced(items, &traits, &Default::default()).unwrap();
        let out = decycle::flatten_bounds::process_module_with_graph(
            module.clone(),
            &graph,
            &syn::parse_quote!(::decycle),
        )
        .to_string();
        // The bound on the cycle needs nothing outside it, so it is gone.
        assert!(out.contains("impl Loop for A"), "{}", out);
        assert!(!out.contains("A : Loop"), "{}", out);
    }
}
