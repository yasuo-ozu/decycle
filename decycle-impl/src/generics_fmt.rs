//! Rendering `syn::Generics` (or one `GenericParam`) to tokens, for generated items whose
//! parameter lists mirror a source item's generics.
//!
//! The only real variation is how a type parameter's bounds are rendered in a declaration
//! (`DeclBounds`). Lifetime and const parameters render the same in every mode, defaults
//! stripped, except that `DeclBounds::Keep` keeps lifetime bounds (`'a: 'b`).

use proc_macro2::TokenStream;
use syn::{GenericParam, Generics, Ident};
use template_quote::quote;

/// How a type parameter's bounds are rendered in a declaration.
#[derive(Clone, Copy)]
pub(crate) enum DeclBounds {
    /// Drop all bounds, lifetime bounds too: `T`. For structural terminator and impl generics.
    Bare,
    /// No user bounds, but relax `Sized`: `T: ?Sized`. Drops lifetime bounds. For ranked marker
    /// and alias generics. The parameter is only held in `PhantomData<*const T>` or behind a
    /// reference, so a `V: ?Sized` cycle must not fail E0277 just by being named.
    #[cfg_attr(not(feature = "unroll_traits"), allow(dead_code))]
    Unsized,
    /// Keep bounds, strip defaults: `T: Bound`, `'a: 'b`. For the ranked re-entry fn and the
    /// ranked trait declaration.
    Keep,
}

/// One generic param as a declaration, per `bounds`. A const param is always `const N: T`, with
/// the default stripped.
pub(crate) fn param_decl(p: &GenericParam, bounds: DeclBounds) -> TokenStream {
    match p {
        GenericParam::Lifetime(l) => match bounds {
            DeclBounds::Keep => quote!(#l),
            DeclBounds::Bare | DeclBounds::Unsized => {
                let lt = &l.lifetime;
                quote!(#lt)
            }
        },
        GenericParam::Const(c) => {
            let mut c = c.clone();
            c.default = None;
            c.eq_token = None;
            quote!(#c)
        }
        GenericParam::Type(t) => match bounds {
            DeclBounds::Bare => {
                let id = &t.ident;
                quote!(#id)
            }
            DeclBounds::Unsized => {
                let id = &t.ident;
                quote!(#id: ?::core::marker::Sized)
            }
            DeclBounds::Keep => {
                let mut t = t.clone();
                t.default = None;
                t.eq_token = None;
                quote!(#t)
            }
        },
    }
}

/// Every param of `g` as a comma-separated declaration list, without angle brackets. With
/// `DeclBounds::Bare`: `'a, Span, const N: usize`.
pub(crate) fn params_decl(g: &Generics, bounds: DeclBounds) -> TokenStream {
    let parts = g.params.iter().map(|p| param_decl(p, bounds));
    quote!( #(#parts),* )
}

/// Every param of `g` as a comma-separated use list, without angle brackets: `'a, Span, N`.
pub(crate) fn params_use(g: &Generics) -> TokenStream {
    let parts = g.params.iter().map(|p| match p {
        GenericParam::Lifetime(l) => {
            let lt = &l.lifetime;
            quote!(#lt)
        }
        GenericParam::Type(t) => {
            let id = &t.ident;
            quote!(#id)
        }
        GenericParam::Const(c) => {
            let id = &c.ident;
            quote!(#id)
        }
    });
    quote!( #(#parts),* )
}

/// Wrap a comma-list in angle brackets, or empty if the list is empty.
pub(crate) fn wrap_angle(inner: &TokenStream) -> TokenStream {
    if inner.is_empty() {
        quote!()
    } else {
        quote!( < #inner > )
    }
}

/// `params` split into its lifetimes and the rest (its type and const parameters), each in order.
#[cfg(feature = "unroll_traits")]
pub(crate) fn split_lifetimes<'a>(
    params: impl IntoIterator<Item = &'a GenericParam>,
) -> (Vec<&'a GenericParam>, Vec<&'a GenericParam>) {
    params
        .into_iter()
        .partition(|p| matches!(p, GenericParam::Lifetime(_)))
}

/// The items of `items` whose `mask` entry is set, in order.
#[cfg(feature = "unroll_traits")]
pub(crate) fn masked<'a, T>(items: &'a [T], mask: &'a [bool]) -> impl Iterator<Item = &'a T> {
    items.iter().zip(mask).filter(|(_, k)| **k).map(|(t, _)| t)
}

/// The idents of `generics`' type and const parameters, in order: what a turbofish names
/// (lifetimes are inferred).
pub(crate) fn type_const_idents(generics: &Generics) -> Vec<Ident> {
    generics
        .params
        .iter()
        .filter_map(|p| match p {
            GenericParam::Type(t) => Some(t.ident.clone()),
            GenericParam::Const(c) => Some(c.ident.clone()),
            _ => None,
        })
        .collect()
}
