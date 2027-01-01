//! Unit tests of the full-resolve engine's own passes.

use syn::{parse_quote, ItemImpl};
use template_quote::quote;

use super::solve;
use crate::analysis::{AnnouncedTrait, AnnouncedType};

fn expand(module: syn::ItemMod) -> String {
    super::process(module, None, &parse_quote!(::decycle), false).to_string()
}

/// The tokens without spaces, to compare with.
fn squish(s: &str) -> String {
    s.split_whitespace().collect()
}

/// The `where` clause of the impl of `trait_` for `ty` in `out` (squished), or `""` without one.
fn where_of(out: &str, head: &str) -> String {
    let squished = squish(out);
    let at = squished
        .find(&squish(head))
        .unwrap_or_else(|| panic!("no `{head}` in {squished}"));
    let rest = &squished[at + squish(head).len()..];
    let body = rest.find('{').unwrap();
    rest[..body].to_string()
}

fn working(local: &str, rules: &str, generics: syn::Generics) -> AnnouncedTrait {
    let local = syn::Ident::new(local, proc_macro2::Span::call_site());
    AnnouncedTrait {
        original: local.clone(),
        local,
        rules: super::rules::parse_rules(rules.parse().unwrap(), &generics).unwrap(),
    }
}

/// The types the tests name, as a module declares them: plain structs, so always sized.
const SIZED: &[&str] = &[
    "A", "B", "C", "X", "Y", "W", "L", "Expr", "Stmt", "Foo", "Bar", "Wrap",
];

fn solve(traits: &[AnnouncedTrait], announced: &[AnnouncedType], impls: &[ItemImpl]) -> String {
    let sized = SIZED.iter().map(|s| s.to_string()).collect();
    solve::solve(traits, announced, impls, &sized)
        .unwrap()
        .to_string()
}

#[test]
fn a_two_impl_cycle_loses_its_bounds() {
    let out = expand(parse_quote! {
        mod m {
            #[decycle] pub trait Eval { fn eval(&self) -> i32; }
            pub struct Expr; pub struct Term;
            impl Eval for Expr where Term: Eval { fn eval(&self) -> i32 { Term.eval() } }
            impl Eval for Term where Expr: Eval { fn eval(&self) -> i32 { 1 } }
        }
    });
    assert_eq!(where_of(&out, "impl Eval for Expr"), "");
    assert_eq!(where_of(&out, "impl Eval for Term"), "");
}

/// A bound outside the cycle stays, and the cycle's leaves reach every impl on it.
#[test]
fn a_cycle_keeps_its_leaves() {
    let out = expand(parse_quote! {
        mod m {
            #[decycle] pub trait Eval { fn eval(&self) -> i32; }
            pub struct A<T>(T); pub struct B<T>(T); pub struct C<T>(T);
            impl<T> Eval for A<T> where B<T>: Eval, T: Clone { fn eval(&self) -> i32 { 0 } }
            impl<T> Eval for B<T> where A<T>: Eval, T: Default { fn eval(&self) -> i32 { 0 } }
            impl<T> Eval for C<T> where A<T>: Eval { fn eval(&self) -> i32 { 0 } }
        }
    });
    assert_eq!(
        where_of(&out, "impl<T> Eval for A<T>"),
        "whereT:Clone,T:Default"
    );
    assert_eq!(
        where_of(&out, "impl<T> Eval for B<T>"),
        "whereT:Default,T:Clone"
    );
    // `C` is not on the cycle, but its bound is: it is replaced by the cycle's leaves too, which
    // is what rustc needs to prove `A<T>: Eval` with `A`'s impl.
    assert_eq!(
        where_of(&out, "impl<T> Eval for C<T>"),
        "whereT:Clone,T:Default"
    );
}

/// `Vec<Box<Stmt>>: Tr` goes through the rules of `Tr`, `Vec<$t>` then `Box<$t>`, to `Stmt: Tr`.
#[test]
fn rules_lead_through_wrappers() {
    let traits = [working(
        "Tr",
        "(Vec<$t:ty>) => { $t: Tr }, (Box<$t>) => { $t: crate::Tr }",
        parse_quote!(),
    )];
    let impls: Vec<ItemImpl> = vec![
        parse_quote!(impl Tr for Expr where Vec<Box<Stmt>>: Tr { }),
        parse_quote!(impl Tr for Stmt where Expr: Tr, u8: Clone { }),
    ];
    let out = solve(&traits, &[], &impls);
    assert_eq!(where_of(&out, "impl Tr for Expr"), "whereu8:Clone");
    assert_eq!(where_of(&out, "impl Tr for Stmt"), "whereu8:Clone");
}

/// Without a rule for `Vec`, `Vec<Stmt>: Tr` is a leaf: it stays as written, and nothing peels it
/// to `Stmt: Tr`.
#[test]
fn an_unmatched_bound_is_a_leaf() {
    let traits = [working("Tr", "(Box<$t:ty>) => { $t: Tr }", parse_quote!())];
    let impls: Vec<ItemImpl> = vec![
        parse_quote!(impl Tr for Expr where Vec<Stmt>: Tr { }),
        parse_quote!(impl Tr for Stmt where Expr: Tr { }),
    ];
    let out = solve(&traits, &[], &impls);
    assert_eq!(where_of(&out, "impl Tr for Expr"), "whereVec<Stmt>:Tr");
    assert_eq!(where_of(&out, "impl Tr for Stmt"), "whereExpr:Tr");
}

/// The parameters of a trait are variables of its rules: `X: TraitA<S>` gives `S`. `u8: TraitA<U>`,
/// which an impl without bounds proves, is left out.
#[test]
fn rules_take_the_arguments_of_the_trait() {
    let traits = [
        working(
            "TraitA",
            "(($a:ty, $b:ty)) => { $a: TraitA<S>, $b: TraitB<S>, S: Default }",
            parse_quote!(<S>),
        ),
        working(
            "TraitB",
            "(($a:ty, $b:ty)) => { $a: TraitB<S>, $b: TraitA<S>, S: Default }",
            parse_quote!(<S>),
        ),
    ];
    let impls: Vec<ItemImpl> = vec![
        parse_quote!(
            impl<U> TraitA<U> for X where (Y, u8): TraitB<U> {}
        ),
        parse_quote!(
            impl<V> TraitB<V> for Y where (u8, X): TraitB<V> {}
        ),
        parse_quote!(
            impl<W> TraitA<W> for u8 {}
        ),
        parse_quote!(
            impl<W> TraitB<W> for u8 {}
        ),
    ];
    let out = solve(&traits, &[], &impls);
    assert_eq!(where_of(&out, "impl<U> TraitA<U> for X"), "whereU:Default");
    assert_eq!(where_of(&out, "impl<V> TraitB<V> for Y"), "whereV:Default");
}

/// A bound on an announced type follows its impl, with the parameters of the impl replaced.
#[test]
fn announced_impls_are_followed() {
    let traits = [working("Pd", "", parse_quote!())];
    let announced = [AnnouncedType {
        local: parse_quote!(Data),
        impls: vec![parse_quote!(
            impl<T> Pd for crate::types::Data<T> where T: Pd {}
        )],
    }];
    let impls: Vec<ItemImpl> = vec![
        parse_quote!(
            impl<T> Pd for A<T>
            where
                T: Clone,
                Data<B<T>>: Pd,
            {
            }
        ),
        parse_quote!(
            impl<T> Pd for B<T>
            where
                T: Clone,
                Data<A<T>>: Pd,
            {
            }
        ),
    ];
    let out = solve(&traits, &announced, &impls);
    assert_eq!(where_of(&out, "impl<T> Pd for A<T>"), "whereT:Clone");
    assert_eq!(where_of(&out, "impl<T> Pd for B<T>"), "whereT:Clone");
}

/// Lifetime bounds of what proves a flattened bound are kept.
#[test]
fn lifetime_bounds_of_a_flattened_cycle_stay() {
    let traits = [working(
        "Count",
        "(($a:ty, $b:ty)) => { $a: Count + 'static, $b: Count }",
        parse_quote!(),
    )];
    let impls: Vec<ItemImpl> = vec![parse_quote!(
        impl<T> Count for W<T> where (T, W<T>): Count {}
    )];
    let out = solve(&traits, &[], &impls);
    assert_eq!(
        where_of(&out, "impl<T> Count for W<T>"),
        "whereT:Count,T:'static"
    );
}

#[test]
fn the_impls_of_an_announced_type_are_added_to_its_announcement() {
    let out = expand(parse_quote! {
        mod m {
            #[decycle] pub trait Pd { fn p(&self); }
            #[decycle::announce::announce(announce = ::decycle::announce)]
            pub struct Data<T>(T);
            impl<T> Pd for Data<T> where T: Pd { fn p(&self) {} }
        }
    });
    let squished = squish(&out);
    assert!(
        squished.contains(&squish(
            &quote!(#[decycle::announce::announce(meta = decycle::impls("1", impl<T> Pd for Data<T> where T: Pd {}), announce = ::decycle::announce)]).to_string()
        )),
        "{squished}"
    );
}

#[test]
fn rules_read_their_metavariables() {
    let generics: syn::Generics = parse_quote!(<'x, const K: usize>);
    let rules = super::rules::parse_rules(
        quote!(([$t:ty; $n:expr]) => { $t: Tr<'x, K> }, (&$l:lifetime $u) => { $u: $l }),
        &generics,
    )
    .unwrap();
    assert_eq!(rules.len(), 2);
    assert_eq!(
        squish(&quote!(#{&rules[0].pattern}).to_string()),
        "[__decycle_rule_t;__decycle_rule_n]"
    );
    assert!(rules[0].params.consts.contains("__decycle_rule_n"));
    assert!(rules[0].params.consts.contains("K"));
    assert!(rules[0].params.lifetimes.contains("'x"));
    // `$t: Tr<'x, K>`, and the implicit `$t: Sized`.
    assert_eq!(rules[0].preds.len(), 2);
    assert!(rules[1].params.lifetimes.contains("'__decycle_rule_l"));
    // Only the implicit `$u: Sized`.
    assert_eq!(rules[1].preds.len(), 1);
    assert_eq!(rules[1].sides.len(), 1);
}

/// A dependency that an impl without bounds proves is left out (`u8: Tr`), but not one whose impl
/// left a bound to rustc (`T::E: Tr` with `T = A`, which cannot be written).
#[test]
fn a_dependency_with_a_bound_left_to_rustc_stays() {
    let traits = [working("Tr", "", parse_quote!())];
    let impls: Vec<ItemImpl> = vec![
        parse_quote!(impl Tr for A where B: Tr, L<A>: Tr, u8: Tr { }),
        parse_quote!(impl Tr for B where A: Tr { }),
        parse_quote!(
            impl<T> Tr for L<T> where T::E: Tr {}
        ),
        parse_quote!(impl Tr for u8 { }),
    ];
    let out = solve(&traits, &[], &impls);
    assert_eq!(where_of(&out, "impl Tr for A"), "whereL<A>:Tr,u8:Tr");
    assert_eq!(where_of(&out, "impl Tr for B"), "whereL<A>:Tr");
}

/// The impl keeps `Self` as written (`&Foo` cannot be written in a `where` clause). The elided
/// lifetime of its header is named for the solver, so that a bound of it can be written in another
/// impl, with the lifetime that the match gives it. The impl keeps its header, as no bound of it
/// names the lifetime.
#[test]
fn an_elided_lifetime_of_the_header_is_named() {
    let traits = [working("Look", "", parse_quote!())];
    let impls: Vec<ItemImpl> = vec![
        parse_quote!(impl Look for &Foo where Self: Copy, Bar: Look { }),
        parse_quote!(impl Look for Bar where &'static Foo: Look { }),
    ];
    let out = solve(&traits, &[], &impls);
    assert_eq!(
        where_of(&out, "impl Look for &Foo"),
        "whereSelf:Copy,&'staticFoo:Copy"
    );
    assert_eq!(where_of(&out, "impl Look for Bar"), "where&'staticFoo:Copy");
}

/// A rule names its own trait by its name: that is the trait, also when the module has another
/// trait of that name (`Tr`, and `other::Tr` used as `OtherTr`).
#[test]
fn a_rule_names_its_own_trait() {
    let mut other = working("Tr", "(Vec<$t:ty>) => { $t: Tr }", parse_quote!());
    other.local = parse_quote!(OtherTr);
    let traits = [working("Tr", "", parse_quote!()), other];
    let impls: Vec<ItemImpl> = vec![
        parse_quote!(impl OtherTr for A where Vec<B>: OtherTr { }),
        parse_quote!(impl OtherTr for B where A: OtherTr { }),
        parse_quote!(impl Tr for C { }),
    ];
    let out = solve(&traits, &[], &impls);
    assert_eq!(where_of(&out, "impl OtherTr for A"), "");
    assert_eq!(where_of(&out, "impl OtherTr for B"), "");
}

/// A raw identifier is a metavariable's name too.
#[test]
fn a_raw_metavariable() {
    let rules = super::rules::parse_rules(
        quote!((Vec<$r#type:ty>) => { $r#type: Tr }),
        &parse_quote!(),
    )
    .unwrap();
    assert_eq!(
        squish(&quote!(#{&rules[0].pattern}).to_string()),
        "Vec<__decycle_rule_type>"
    );
}

/// When a bound that replaces a cyclic one names an elided lifetime of the header, the header names
/// it, which is the same impl.
#[test]
fn a_bound_that_needs_an_elided_lifetime_names_it() {
    let traits = [working("Look", "", parse_quote!())];
    let impls: Vec<ItemImpl> = vec![
        parse_quote!(impl Look for &Foo where Self: Copy, Wrap<Self>: Look { }),
        parse_quote!(
            impl<'a> Look for Wrap<&'a Foo> where &'a Foo: Look {}
        ),
    ];
    let out = solve(&traits, &[], &impls);
    assert_eq!(
        where_of(
            &out,
            "#[allow(clippy::needless_lifetimes)] impl<'__decycle_elided_0> Look for &'__decycle_elided_0 Foo"
        ),
        "whereSelf:Copy,&'__decycle_elided_0Foo:Copy"
    );
}

/// The implicit `T: Sized` of an impl on a cycle is carried to the other impls of the cycle, in
/// their terms: `A<T>: Marker` needs `B<T>: Marker`, whose impl needs `T: Sized`. It is left out
/// where it holds anyway: `B`'s own `T` is sized.
#[test]
fn an_implicit_sized_is_carried() {
    let traits = [working("Marker", "", parse_quote!())];
    let impls: Vec<ItemImpl> = vec![
        parse_quote!(
            impl<T: ?Sized> Marker for A<T> where B<T>: Marker {}
        ),
        parse_quote!(
            impl<T> Marker for B<T> where A<T>: Marker {}
        ),
    ];
    let out = solve(&traits, &[], &impls);
    assert_eq!(
        where_of(&out, "impl<T: ?Sized> Marker for A<T>"),
        "whereT:::core::marker::Sized"
    );
    assert_eq!(where_of(&out, "impl<T> Marker for B<T>"), "");
}

/// A rule's type metavariable is `Sized` unless the rule says `$t: ?Sized`.
#[test]
fn a_rule_metavariable_is_sized_unless_it_says_otherwise() {
    let traits = [working(
        "Tr",
        "((W, $t:ty)) => { $t: Tr }, (($t:ty,)) => { $t: ?Sized + Tr }",
        parse_quote!(),
    )];
    let impls: Vec<ItemImpl> = vec![
        parse_quote!(
            impl<T: ?Sized> Tr for A<T> where (W, B<T>): Tr {}
        ),
        parse_quote!(
            impl<T: ?Sized> Tr for B<T> where (A<T>,): Tr {}
        ),
    ];
    // `B<T>` is not known to be sized with `T: ?Sized`.
    let sized = ["W"].iter().map(|s| s.to_string()).collect();
    let out = solve::solve(&traits, &[], &impls, &sized)
        .unwrap()
        .to_string();
    assert_eq!(
        where_of(&out, "impl<T: ?Sized> Tr for A<T>"),
        "whereB<T>:::core::marker::Sized"
    );
}

/// A trait that the module renames in its `#[decycle] use` is announced by its own name, which the
/// modules reading the impls know.
#[test]
fn announced_impls_name_a_renamed_trait_by_its_own_name() {
    let out = expand(parse_quote! {
        mod m {
            #[decycle] use super::Count as Cnt;
            #[decycle::announce::announce(announce = ::decycle::announce)]
            pub struct Data<T>(T);
            impl<T> Cnt for Data<T> where T: Cnt, <T as Cnt>::Out: Clone { fn count(&self) {} }
        }
    });
    let squished = squish(&out);
    assert!(
        squished.contains(&squish(
            &quote!(meta = decycle::impls("1", impl<T> Count for Data<T> where T: Count, <T as Count>::Out: Clone {})).to_string()
        )),
        "{squished}"
    );
}

/// `Self` in an announced impl is the type as the bound names it.
#[test]
fn self_in_an_announced_impl_is_the_type_of_the_bound() {
    let traits = [working("Pd", "", parse_quote!())];
    let announced = [AnnouncedType {
        local: parse_quote!(Data),
        impls: vec![parse_quote!(
            impl<T> Pd for crate::types::Data<T>
            where
                Self: Clone,
                T: Pd,
            {
            }
        )],
    }];
    let impls: Vec<ItemImpl> = vec![parse_quote!(impl Pd for A where Data<A>: Pd {})];
    let out = solve(&traits, &announced, &impls);
    assert_eq!(where_of(&out, "impl Pd for A"), "whereData<A>:Clone");
}

/// The impls of an announced type are announced with `Self` as written.
#[test]
fn announced_impls_keep_self() {
    let out = expand(parse_quote! {
        mod m {
            #[decycle] pub trait Pd { fn p(&self); }
            #[decycle::announce::announce(announce = ::decycle::announce)]
            pub struct Data<T>(T);
            impl<T> Pd for Data<T> where Self: Clone, T: Pd { fn p(&self) {} }
        }
    });
    let squished = squish(&out);
    assert!(
        squished.contains(&squish(
            &quote!(meta = decycle::impls("1", impl<T> Pd for Data<T> where Self: Clone, T: Pd {}))
                .to_string()
        )),
        "{squished}"
    );
}

/// `cfg` inside `cfg_attr`: the condition under which the impl stays, and what is left of the
/// attribute.
#[test]
fn a_cfg_inside_cfg_attr_is_a_condition() {
    let meta: syn::Meta = parse_quote!(cfg_attr(unix, cfg(feature = "a"), allow(dead_code)));
    let (condition, rest) = super::cfg_condition(&meta).unwrap();
    assert_eq!(
        squish(&condition.to_string()),
        squish(&quote!(any(not(unix), all(feature = "a"))).to_string())
    );
    assert_eq!(
        squish(&quote!(#rest).to_string()),
        squish(&quote!(cfg_attr(unix, allow(dead_code))).to_string())
    );
    let nested: syn::Meta = parse_quote!(cfg_attr(unix, cfg_attr(windows, cfg(test))));
    let (condition, rest) = super::cfg_condition(&nested).unwrap();
    assert_eq!(
        squish(&condition.to_string()),
        squish(&quote!(any(not(unix), all(any(not(windows), all(test))))).to_string())
    );
    assert!(rest.is_none());
    assert!(super::cfg_condition(&parse_quote!(cfg_attr(unix, allow(dead_code)))).is_none());
}

/// A bound under `for<..>` is followed, its lifetimes fixed names. A predicate of the impl it
/// reaches that names one of them takes the `for<..>`; one that does not, does not. Carried into
/// `Sub`'s impl, which declares `'r`, the `for<'r>` is renamed: it would shadow it (`E0496`). There
/// it states `&'r u8: Clone` already, which is dropped: rustc finds the two ambiguous (`E0283`).
#[test]
fn a_bound_under_for_is_followed() {
    let out = expand(parse_quote! {
        mod m {
            #[decycle] pub trait Tr<A> { fn f(&self); }
            pub struct List; pub struct Sub<'r>(&'r u8);
            impl<A> Tr<A> for List where for<'r> Sub<'r>: Tr<A> { fn f(&self) {} }
            impl<'r, A> Tr<A> for Sub<'r> where List: Tr<A>, &'r u8: Clone { fn f(&self) {} }
        }
    });
    assert_eq!(
        where_of(&out, "impl<A> Tr<A> for List"),
        "wherefor<'r>&'ru8:Clone"
    );
    assert_eq!(
        where_of(&out, "impl<'r, A> Tr<A> for Sub<'r>"),
        "wherefor<'r1>&'r1u8:Clone"
    );
}

/// `B: for<'r> Tr<&'r u8>` is `for<'r> B: Tr<&'r u8>`, on a cycle with `for<'r> A: Tr<&'r u8>`.
/// `B`'s own bound `A: Tr<&'y u8>` leads to that cycle, but is not on it: it stays. A bound under
/// two `for<..>` is left as written.
#[test]
fn a_for_on_the_bound_is_the_predicates() {
    let out = expand(parse_quote! {
        mod m {
            #[decycle] pub trait Tr<A> { fn f(&self); }
            pub struct A; pub struct B; pub struct C;
            impl<'x> Tr<&'x u8> for A where B: for<'r> Tr<&'r u8> { fn f(&self) {} }
            impl<'y> Tr<&'y u8> for B where A: Tr<&'y u8> { fn f(&self) {} }
            impl Tr<&'static u8> for C where for<'r> B: for<'s> Tr<&'r u8> { fn f(&self) {} }
        }
    });
    assert_eq!(where_of(&out, "impl<'x> Tr<&'x u8> for A"), "");
    assert_eq!(
        where_of(&out, "impl<'y> Tr<&'y u8> for B"),
        "whereA:Tr<&'yu8>"
    );
    assert_eq!(
        where_of(&out, "impl Tr<&'static u8> for C"),
        "wherefor<'r>B:for<'s>Tr<&'ru8>"
    );
}
