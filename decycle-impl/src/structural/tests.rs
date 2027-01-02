//! Unit tests of the structural engine's own passes.

use syn::parse_quote;

fn expand(module: syn::ItemMod) -> String {
    crate::structural::process_module(module, &parse_quote!(::decycle)).to_string()
}

/// Cycle members `A` and `B` share leaf premises, so `A`'s impls also carry `B`'s `T: Clone`.
/// `C` (outside the cycle) and the disjoint cycle `D`, `E` do not get it.
#[test]
fn cycle_members_share_their_leaf_premises() {
    let out = expand(parse_quote! {
        mod m {
            #[decycle] pub trait Tr<T> { fn f(&self, t: &T) -> u32; }
            pub struct A; pub struct B; pub struct C; pub struct D; pub struct E;
            impl<T> Tr<T> for A where B: Tr<T> { fn f(&self, t: &T) -> u32 { B.f(t) } }
            impl<T> Tr<T> for B where A: Tr<T>, T: Clone { fn f(&self, t: &T) -> u32 { 0 } }
            impl<T> Tr<T> for C where A: Tr<T> { fn f(&self, t: &T) -> u32 { 1 } }
            impl<T> Tr<T> for D where E: Tr<T>, T: Default { fn f(&self, t: &T) -> u32 { 2 } }
            impl<T> Tr<T> for E where D: Tr<T> { fn f(&self, t: &T) -> u32 { 3 } }
        }
    });
    let squished: String = out.split_whitespace().collect();
    let impls_for = |ty: &str| -> Vec<&str> {
        squished
            .split("impl<")
            .filter(|chunk| chunk.contains(&format!("for{ty}")))
            .collect()
    };
    for ty in ["A", "B"] {
        let headers = impls_for(ty);
        assert!(!headers.is_empty(), "{ty} has generated impls");
        assert!(
            headers
                .iter()
                .all(|h| h.contains("T:Clone") && !h.contains("T:Default")),
            "{ty}'s impls carry the cycle's premise, and only it: {headers:?}"
        );
    }
    let c = impls_for("C");
    assert!(
        c.iter()
            .all(|h| !h.contains("Clone") && !h.contains("Default")),
        "C is outside the cycle: {c:?}"
    );
    for ty in ["D", "E"] {
        assert!(
            impls_for(ty)
                .iter()
                .all(|h| h.contains("T:Default") && !h.contains("Clone")),
            "{ty}'s cycle shares its own premise only"
        );
    }
}

/// A cross-trait cycle shares premises through its bounds: `Term`'s `U: Clone` reaches `Expr` as
/// `T: Clone`. `U: 'u` has no mapping and stays on `Term`. The `L`, `R` cycle keeps its own.
#[test]
fn cross_trait_cycle_members_share_their_mapped_premises() {
    let out = expand(parse_quote! {
        mod m {
            #[decycle] pub trait Eval<T> { fn eval(&self, t: &T) -> u32; }
            #[decycle] pub trait Size<T> { fn size(&self, t: &T) -> u32; }
            pub struct Expr; pub struct Term; pub struct L; pub struct R;
            impl<T> Eval<T> for Expr where Term: Size<T> { fn eval(&self, t: &T) -> u32 { 0 } }
            impl<'u, U> Size<U> for Term where Expr: Eval<U>, U: Clone + 'u {
                fn size(&self, t: &U) -> u32 { 0 }
            }
            impl<T> Eval<T> for L where R: Eval<T> { fn eval(&self, t: &T) -> u32 { 1 } }
            impl<T> Eval<T> for R where L: Eval<T>, T: Default { fn eval(&self, t: &T) -> u32 { 2 } }
        }
    });
    let squished: String = out.split_whitespace().collect();
    let impls_for = |ty: &str| -> Vec<&str> {
        squished
            .split("impl<")
            .filter(|chunk| chunk.contains(&format!("for{ty}")))
            .collect()
    };
    let expr = impls_for("Expr");
    assert!(!expr.is_empty(), "Expr has generated impls");
    assert!(
        expr.iter()
            .all(|h| h.contains("T:Clone") && !h.contains("'u") && !h.contains("Default")),
        "Expr's impls carry `Term`'s premise in its own terms, and only it: {expr:?}"
    );
    let term = impls_for("Term");
    assert!(
        term.iter()
            .all(|h| !h.contains("T:Clone") && !h.contains("Default")),
        "Term gains nothing: {term:?}"
    );
    for ty in ["L", "R"] {
        assert!(
            impls_for(ty)
                .iter()
                .all(|h| h.contains("T:Default") && !h.contains("Clone")),
            "{ty}'s cycle shares its own premise only"
        );
    }
}

/// A bound on a wrapper the module implements reaches a member only through what the wrapper's
/// impl demands. `Keep`'s impl bounds its argument, so `Eager` gets `Term`'s `T: Clone`. `Tag`'s
/// impl needs nothing of it, so `Lazy` gets nothing, by name either. A wrapper whose impl is not in
/// the module (`Box`) is taken to need its member.
#[test]
fn a_wrapper_the_module_implements_passes_on_what_its_impl_demands() {
    let out = expand(parse_quote! {
        mod m {
            #[decycle] pub trait Size<T> { fn size(&self, t: &T) -> u32; }
            pub struct Tag<X>(X); pub struct Keep<X>(X);
            pub struct Term; pub struct Lazy; pub struct Eager; pub struct Boxed;
            impl<T, X> Size<T> for Tag<X> { fn size(&self, t: &T) -> u32 { 0 } }
            impl<T, X: Size<T>> Size<T> for Keep<X> { fn size(&self, t: &T) -> u32 { 0 } }
            impl<T> Size<T> for Lazy where Tag<Term>: Size<T> {
                fn size(&self, t: &T) -> u32 { 0 }
            }
            impl<T> Size<T> for Eager where Keep<Term>: Size<T> {
                fn size(&self, t: &T) -> u32 { 0 }
            }
            impl<T> Size<T> for Boxed where Box<Term>: Size<T> {
                fn size(&self, t: &T) -> u32 { 0 }
            }
            impl<T> Size<T> for Term where Lazy: Size<T>, Eager: Size<T>, Boxed: Size<T>, T: Clone {
                fn size(&self, t: &T) -> u32 { 0 }
            }
        }
    });
    let squished: String = out.split_whitespace().collect();
    let impls_for = |ty: &str| -> Vec<&str> {
        squished
            .split("impl<")
            .filter(|chunk| chunk.contains(&format!("for{ty}")))
            .collect()
    };
    for ty in ["Eager", "Boxed"] {
        let headers = impls_for(ty);
        assert!(!headers.is_empty(), "{ty} has generated impls");
        assert!(
            headers.iter().all(|h| h.contains("T:Clone")),
            "{ty} reaches `Term`: {headers:?}"
        );
    }
    let lazy = impls_for("Lazy");
    assert!(!lazy.is_empty(), "Lazy has generated impls");
    assert!(
        lazy.iter().all(|h| !h.contains("Clone")),
        "Lazy reaches nothing through `Tag`: {lazy:?}"
    );
}

/// `Self` in an array length, a const argument, or a fn-pointer parameter attribute still makes
/// the parameter cast, like any other `Self`-mentioning parameter.
#[test]
fn self_in_an_array_length_a_const_argument_or_an_attribute_is_cast() {
    let out = expand(parse_quote! {
        mod m {
            pub struct Wrap<const K: usize>;
            #[decycle] pub trait Tr {
                const N: usize;
                fn arr(&self, xa: [u8; 3]) -> u8;
                fn cst(&self, xc: Wrap<3>) -> u8;
                fn attr(&self, xf: fn(u8) -> u8) -> u8;
            }
            pub struct A; pub struct B;
            impl Tr for A where B: Tr {
                const N: usize = 3;
                fn arr(&self, xa: [u8; Self::N]) -> u8 { 0 }
                fn cst(&self, xc: Wrap<{ Self::N }>) -> u8 { 0 }
                fn attr(&self, xf: fn(#[doc = Self::DOC] u8) -> u8) -> u8 { 0 }
            }
            impl Tr for B where A: Tr {
                const N: usize = 3;
                fn arr(&self, xb: [u8; 3]) -> u8 { 0 }
                fn cst(&self, xd: Wrap<3>) -> u8 { 0 }
                fn attr(&self, xg: fn(u8) -> u8) -> u8 { 0 }
            }
        }
    });
    let squished: String = out.split_whitespace().collect();
    for arg in ["xa", "xc", "xf"] {
        assert!(
            squished.contains(&format!(">({arg})")),
            "`{arg}` is cast:\n{out}"
        );
    }
    for arg in ["xb", "xd", "xg"] {
        assert!(
            !squished.contains(&format!(">({arg})")),
            "`{arg}` is forwarded:\n{out}"
        );
    }
}

/// A module of `n` members `M0..`, each with `k` `#[decycle]` traits `T0..`. Member `Mi`'s impl
/// of each trait is bounded by a `d`-deep nested tuple around the next member,
/// `(((M1, L), L), ..)`, and each tuple impl asks both parts for all `k` traits. With `every`,
/// each bound names all `k` traits. With `inside`, `L`'s impls are in the module.
fn nested_tuples(n: usize, d: usize, k: usize, every: bool, inside: bool) -> String {
    let traits: Vec<String> = (0..k).map(|t| format!("T{t}<A>")).collect();
    let all = traits.join(" + ");
    let mut src = String::from("mod m { use super::L;\n");
    for t in 0..k {
        src += &format!(
            "#[decycle] pub trait T{t}<A> {{ fn f{t}(&self) -> u32; }}\n\
             impl<A, X: {all}, Y: {all}> T{t}<A> for (X, Y) {{ \
             fn f{t}(&self) -> u32 {{ self.0.f{t}() + self.1.f{t}() }} }}\n"
        );
        if inside {
            src += &format!("impl T{t}<u8> for L {{ fn f{t}(&self) -> u32 {{ 1 }} }}\n");
        }
    }
    for i in 0..n {
        let mut ty = format!("M{}", (i + 1) % n);
        for _ in 0..d {
            ty = format!("({ty}, L)");
        }
        src += &format!("pub struct M{i};\n");
        for t in 0..k {
            let bound = if every {
                all.clone()
            } else {
                format!("T{t}<A>")
            };
            src += &format!(
                "impl<A> T{t}<A> for M{i} where {ty}: {bound} {{ fn f{t}(&self) -> u32 {{ 1 }} }}\n"
            );
        }
    }
    src + "}"
}

/// The walks over what the module's wrappers demand remember what they read. A nested tuple that
/// asks several traits of each part reaches the same part under the same trait along `k^d` ways:
/// `(1, 8, 5)` took minutes, and main's `(1, 7, 4)` with every trait in each bound half a minute.
#[test]
fn nested_wrappers_that_ask_several_traits_expand_in_time() {
    let shapes = [
        (1, 8, 5, false, true),
        (1, 8, 5, false, false),
        (10, 7, 4, false, true),
        (1, 7, 4, true, false),
        (1, 7, 4, true, true),
    ];
    for (n, d, k, every, inside) in shapes {
        let src = nested_tuples(n, d, k, every, inside);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let module: syn::ItemMod = syn::parse_str(&src).expect("the module parses");
            let _ = tx.send(expand(module).contains("__M0Term_"));
        });
        let unrolled = rx
            .recv_timeout(std::time::Duration::from_secs(20))
            .unwrap_or_else(|_| panic!("{:?} expands within 20 s", (n, d, k, every, inside)));
        assert!(unrolled, "{:?} is unrolled", (n, d, k, every, inside));
    }
}
