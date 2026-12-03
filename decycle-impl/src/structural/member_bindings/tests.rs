use super::*;
use syn::{parse_quote, TypeParamBound, WherePredicate};

/// The bindings `pred` gets from `impls`, as `ident = type` strings in token form.
fn bindings(
    pred: WherePredicate,
    impls: &[ItemImpl],
    members: &[&str],
    receiving: Generics,
) -> Vec<String> {
    let WherePredicate::Type(pt) = pred else {
        panic!("a type predicate")
    };
    let TypeParamBound::Trait(tb) = &pt.bounds[0] else {
        panic!("a trait bound")
    };
    let members = members.iter().map(|m| m.to_string()).collect();
    member_bindings(
        &pt.bounded_ty,
        tb.path.segments.last().unwrap(),
        impls,
        &members,
        &receiving,
    )
    .into_iter()
    .map(|(ident, ty)| format!("{} = {}", ident, tokens(&ty)))
    .collect()
}

fn path(p: Path) -> String {
    tokens(&p)
}

fn binding(ident: &str, ty: Type) -> String {
    format!("{} = {}", ident, tokens(&ty))
}

#[test]
fn maps_the_member_parameters_through_the_bound() {
    let impls: Vec<ItemImpl> = vec![parse_quote! {
        impl<B, T> Tr<B> for Stmt<T> where Leaf: crate::Tr<B> {
            type Error = <Leaf as crate::Tr<B>>::Error;
            type Out = Vec<(B, T)>;
            fn run() {}
        }
    }];
    assert_eq!(
        bindings(
            parse_quote!(Stmt<S>: Tr<A>),
            &impls,
            &["Expr", "Stmt"],
            parse_quote!(<A, S>)
        ),
        [
            binding("Error", parse_quote!(<Leaf as crate::Tr<A>>::Error)),
            binding("Out", parse_quote!(Vec<(A, S)>)),
        ]
    );
}

#[test]
fn substitutes_all_parameters_at_once() {
    // `A ↦ S` and `S ↦ A`: substituting one after the other would give `(A, A)` or `(S, S)`.
    let impls: Vec<ItemImpl> = vec![parse_quote! {
        impl<A, S> Tr<A> for Stmt<S> { type Out = (A, S); }
    }];
    assert_eq!(
        bindings(
            parse_quote!(Stmt<A>: Tr<S>),
            &impls,
            &["Stmt"],
            parse_quote!(<A, S>)
        ),
        [binding("Out", parse_quote!((S, A)))]
    );
}

#[test]
fn maps_lifetimes() {
    let impls: Vec<ItemImpl> = vec![parse_quote! {
        impl<'a, T> Tr for Stmt<'a, T> { type Out = &'a T; }
    }];
    assert_eq!(
        bindings(
            parse_quote!(Stmt<'b, U>: Tr),
            &impls,
            &["Stmt"],
            parse_quote!(<'b, U>)
        ),
        [binding("Out", parse_quote!(&'b U))]
    );
}

#[test]
fn picks_the_impl_whose_trait_arguments_match() {
    let impls: Vec<ItemImpl> = vec![
        parse_quote! { impl Tr<u8> for Stmt { type Out = u16; } },
        parse_quote! { impl Tr<char> for Stmt { type Out = u32; } },
        parse_quote! { impl Other<char> for Stmt { type Out = u64; } },
    ];
    let none: Generics = parse_quote!();
    assert_eq!(
        bindings(
            parse_quote!(Stmt: Tr<char>),
            &impls,
            &["Stmt"],
            none.clone()
        ),
        [binding("Out", parse_quote!(u32))]
    );
    // A parameter of the receiving impl is neither `u8` nor `char`: no impl is known to apply.
    assert!(bindings(
        parse_quote!(Stmt: Tr<A>),
        &impls,
        &["Stmt"],
        parse_quote!(<A>)
    )
    .is_empty());
}

#[test]
fn a_receiving_parameter_is_not_the_type_it_shadows() {
    // The receiving impl's `Leaf` is its own parameter, not the struct the member's impl names.
    let impls: Vec<ItemImpl> = vec![parse_quote! { impl Tr for Stmt<Leaf> { type Out = u8; } }];
    assert!(bindings(
        parse_quote!(Stmt<Leaf>: Tr),
        &impls,
        &["Stmt"],
        parse_quote!(<Leaf>)
    )
    .is_empty());
    // And a name in the type the receiving impl's parameter would capture is skipped.
    let impls: Vec<ItemImpl> = vec![parse_quote! { impl<T> Tr for Stmt<T> { type Out = Leaf; } }];
    assert!(bindings(
        parse_quote!(Stmt<S>: Tr),
        &impls,
        &["Stmt"],
        parse_quote!(<S, Leaf>)
    )
    .is_empty());
}

#[test]
fn accepts_the_self_qualified_spelling() {
    let impls: Vec<ItemImpl> = vec![parse_quote! { impl<T> Tr for Stmt<T> { type Out = T; } }];
    assert_eq!(
        bindings(
            parse_quote!(self::Stmt<S>: Tr),
            &impls,
            &["Stmt"],
            parse_quote!(<S>)
        ),
        [binding("Out", parse_quote!(S))]
    );
}

#[test]
fn two_matching_impls_give_nothing() {
    // `#[cfg]` alternatives: both headers match, and which one is compiled is not known here.
    let impls: Vec<ItemImpl> = vec![
        parse_quote! { #[cfg(feature = "a")] impl Tr for Stmt { type Out = u8; } },
        parse_quote! { #[cfg(not(feature = "a"))] impl Tr for Stmt { type Out = u16; } },
    ];
    assert!(bindings(parse_quote!(Stmt: Tr), &impls, &["Stmt"], parse_quote!()).is_empty());
}

#[test]
fn skips_what_cannot_be_said_at_the_bound() {
    let impls: Vec<ItemImpl> = vec![parse_quote! {
        impl<A, T: Iterator> Tr<A> for Stmt<T> {
            type ViaSelf = Vec<Self>;
            type ViaMember = Box<Expr<T>>;
            type ViaMemberProjection = <Expr<T> as Tr<A>>::ViaSelf;
            type Shorthand = T::Item;
            type Gat<X> = (X, T);
            #[cfg(feature = "a")]
            type Gated = T;
            type Kept = Option<T>;
        }
    }];
    assert_eq!(
        bindings(
            parse_quote!(Stmt<S>: Tr<A>),
            &impls,
            &["Expr", "Stmt"],
            parse_quote!(<A, S>)
        ),
        [binding("Kept", parse_quote!(Option<S>))]
    );
}

#[test]
fn skips_a_const_parameter_in_the_type() {
    let impls: Vec<ItemImpl> = vec![parse_quote! {
        impl<const N: usize> Tr<N> for Stmt { type Out = [u8; N]; type Plain = u8; }
    }];
    assert_eq!(
        bindings(
            parse_quote!(Stmt: Tr<M>),
            &impls,
            &["Stmt"],
            parse_quote!(<const M: usize>)
        ),
        [binding("Plain", parse_quote!(u8))]
    );
}

#[test]
fn keeps_a_binding_the_bound_already_has() {
    let impls: Vec<ItemImpl> = vec![parse_quote! {
        impl<T> Tr for Stmt<T> { type Error = u8; type Out = T; }
    }];
    assert_eq!(
        bindings(
            parse_quote!(Stmt<S>: Tr<Error = u8>),
            &impls,
            &["Stmt"],
            parse_quote!(<S>)
        ),
        [binding("Out", parse_quote!(S))]
    );
}

#[test]
fn adds_bindings_after_the_arguments() {
    let mut bare: Path = parse_quote!(Tr);
    add_bindings(&mut bare, vec![(parse_quote!(Out), parse_quote!(u8))]);
    assert_eq!(tokens(&bare), path(parse_quote!(Tr<Out = u8>)));
    let mut with_args: Path = parse_quote!(crate::Tr<A>);
    add_bindings(&mut with_args, vec![(parse_quote!(Out), parse_quote!(u8))]);
    assert_eq!(
        tokens(&with_args),
        path(parse_quote!(crate::Tr<A, Out = u8>))
    );
    let mut untouched: Path = parse_quote!(Tr<A>);
    add_bindings(&mut untouched, Vec::new());
    assert_eq!(tokens(&untouched), path(parse_quote!(Tr<A>)));
}
