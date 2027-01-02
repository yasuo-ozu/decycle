//! The checks of a `#[decycle]` trait that depend on the trait alone. Both engines run them when a
//! module receives the trait, and `decycle::check` runs them at the trait's definition, so they
//! are compiled without the `unroll_traits` feature too.

use crate::names::{trait_fns, type_has};
use proc_macro_error::*;
use syn::*;
use template_quote::quote;

/// True iff the return type mentions `impl Trait`. Such a method has no nameable fn-pointer type
/// (`fn(...) -> impl Trait` is E0562), so re-entry cannot carry it. Used to reject it early.
pub(crate) fn sig_has_impl_trait_output(sig: &Signature) -> bool {
    matches!(&sig.output, ReturnType::Type(_, t)
        if type_has(t, &|t| matches!(t, Type::ImplTrait(_))))
}

/// Rejects a default on a `#[decycle]` trait's generic parameter (`trait Ca<T = u8>`).
///
/// Later stages assume a use site's written arguments match the declared params one for one:
///
/// * The ranked trait strips defaults, while each use site copies the written args and inserts
///   the rank. So `impl Ca for A` would expand to `CaRanked<Rank>` against a two-param trait:
///   E0107 errors about generated internals.
/// * `fingerprint_expr` zips declared params with written args, so two instantiations that
///   differ only in an omitted argument would share a key.
///
/// Supporting defaults would mean padding every trait path decycle sees, including paths in user
/// bodies, which decycle never reads. The workaround is one line: drop the default and write the
/// argument.
pub(crate) fn check_no_defaulted_trait_generics(trait_: &ItemTrait) {
    for param in &trait_.generics.params {
        let (ident, default) = match param {
            GenericParam::Type(tp) => (&tp.ident, tp.default.as_ref().map(|d| quote!(#d))),
            GenericParam::Const(cp) => (&cp.ident, cp.default.as_ref().map(|d| quote!(#d))),
            GenericParam::Lifetime(_) => continue,
        };
        if let Some(default) = default {
            abort!(
                param,
                "decycle: generic parameter `{}` of #[decycle] trait `{}` cannot have a default",
                ident,
                &trait_.ident;
                help = "decycle re-spells every use of `{}` with a synthesized rank argument inserted into the argument list the user WROTE, so each use site has to spell every parameter; a default lets a use site leave `{}` out, and that expands to a rank-lowered path with too few arguments. Drop the `= {}` and write `{}` at every use site.",
                &trait_.ident,
                ident,
                default,
                ident
            );
        }
    }
}

/// Rejects return-position `impl Trait` and `async fn` in trait methods, for both engines. The
/// ranked re-entry fn-pointer type `fn(..) -> impl Trait` is not nameable (E0562), and the
/// structural layout cast cannot reinterpret an opaque return type. An `async fn` returns such an
/// opaque `impl Future`. An associated type or a boxed future works with both engines.
pub(crate) fn check_no_impl_trait_output_in(trait_: &ItemTrait) {
    for tf in trait_fns(trait_) {
        if let Some(a) = &tf.sig.asyncness {
            abort!(
                a,
                "decycle: `async fn` in method `{}` of #[decycle] trait `{}` is not supported — its `impl Future` return is an opaque type, like a return-position `impl Trait`", tf.sig.ident, trait_.ident;
                help = "return a boxed future (`-> Pin<Box<dyn Future<Output = ..>>>`), or declare an associated type on the trait and return it"
            );
        }
        if sig_has_impl_trait_output(&tf.sig) {
            abort!(
                &tf.sig.output,
                "decycle: return-position `impl Trait` in method `{}` of #[decycle] trait `{}` is not supported", tf.sig.ident, trait_.ident;
                help = "declare an associated type on the trait and return it instead (e.g. `type Output; fn m(&self) -> Self::Output`)"
            );
        }
    }
}

/// Checks the rules that depend on the trait alone, at its definition. A `#[decycle]` module or
/// `#[decycle] use` checks them again when it receives the trait; running them here puts the
/// error at the trait. Aborts at the first violation.
///
/// These are the `unroll_traits` engine's rules, the stricter set. Use `check_trait_structural`
/// for a trait meant for `#[decycle(wrap_types)]` only.
///
/// Behind `decycle::check`, which an announced trait lists among the options of `#[announce]`.
pub fn check_trait(trait_: &ItemTrait) {
    check_no_defaulted_trait_generics(trait_);
    check_no_impl_trait_output_in(trait_);
}

/// `check_trait` for a trait used with `#[decycle(wrap_types)]`: only the rules both engines share
/// (no `async fn`, no return-position `impl Trait`). Param defaults are allowed: the `wrap_types`
/// engine adds no rank argument.
///
/// Behind `decycle::check(wrap_types)`.
pub fn check_trait_structural(trait_: &ItemTrait) {
    check_no_impl_trait_output_in(trait_);
}
