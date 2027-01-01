use proc_macro2::TokenStream;
use proc_macro_error::*;
use std::collections::HashSet;
use syn::punctuated::Punctuated;
use syn::*;
use template_quote::quote;

/// Error for a `#[decycle]` trait named with `Fn(...)` sugar (`where B: Cb(usize) -> usize`): the
/// ranked rewrite must add a `Rank` argument, which parenthesized arguments cannot carry.
const PARENTHESIZED_ARGS_MSG: &str =
    "unsupported parenthesized generic arguments on a #[decycle] trait";

/// The head (outermost path) ident of a type: `Box` for `Box<Stmt>`, `Stmt` for `Stmt<S>`.
/// `None` for a non-path type (`&Stmt`, `(A, B)`) or a `<T as Tr>::X` qself.
///
/// It reads the last segment, so use it only on the self type of an impl taken over, which is
/// spelled bare. To read the type of a bound, use `ranked_target`.
pub fn type_head_ident(ty: &Type) -> Option<Ident> {
    match ty {
        Type::Path(TypePath { qself: None, path }) => path.segments.last().map(|s| s.ident.clone()),
        _ => None,
    }
}

/// What the ranked chain finds at the type of a bound on a `#[decycle]` trait, when it descends it
/// (see `ranked_target`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    /// `Self`.
    SelfType,
    /// One of the impl's type parameters, bare (`T`).
    Param,
    /// A type whose head is a participant, named bare or with `self::`: `B`, `Stmt<S>`, or
    /// `Vec<u8>` beside `impl<T: Tr> Tr for Vec<T>`.
    Member,
    /// A type that names a participant inside it by its bare name, but has no participant head:
    /// a wrapper `peel` kept whole, such as `(B, crate::other::Leaf)`.
    Wrapper,
}

/// The ranked engine's one test of whether a bound on a `#[decycle]` trait is an edge or a premise.
/// `ty` is the bound's type, `heads` are the heads of the self types of the impls taken over, and
/// `params` are the type parameters in scope. `None` means a premise: the bound is kept on the
/// original trait. Any other answer is an edge, which the rank chain descends.
///
/// A participant is read only by the name the module gives it: bare, or with `self::`. Any other
/// path is the opt-out and names the item itself, even when its last segment is a participant's:
/// `crate::p1::B: Tr` beside `use crate::p1::B;`, or `::std::vec::Vec<u8>: Tr` beside
/// `impl<T: Tr> Tr for Vec<T>`. So a cycle through such a path fails to compile, as documented.
///
/// Every place that tells edges from premises uses this: the peel, the premise sharing of
/// `process_module`, and `finalize` (the rank rewrite, the registrations, the wrapper plans and
/// the coverage pass). If they disagreed, a frame could miss a premise that its ranked chain needs,
/// skip a registration, and panic past the floor.
///
/// It sees through parentheses and invisible groups (a `$t:ty` fragment of a `macro_rules!`), which
/// the engine also takes off an impl's header first (`names::ungroup_impl_header`).
///
/// It works on the impls before `nesting` and after it. `nesting` renames a cycle type the module
/// declares (`B` to `__DecycleNat_B_m`) in its bare spellings only, so a bare name stays bare and
/// keeps matching its renamed head, and a path such as `crate::m::B` keeps not matching it.
pub(crate) fn ranked_target(
    ty: &Type,
    heads: &HashSet<Ident>,
    params: &HashSet<Ident>,
) -> Option<Target> {
    let ty = crate::names::strip_parens(ty);
    if let Type::Path(TypePath { qself: None, path }) = ty {
        if path.is_ident("Self") {
            return Some(Target::SelfType);
        }
        if path.leading_colon.is_none()
            && path.segments.len() == 1
            && params.contains(&path.segments[0].ident)
        {
            return Some(Target::Param);
        }
    }
    if crate::names::local_type_head_ident(ty).is_some_and(|h| heads.contains(&h)) {
        Some(Target::Member)
    } else if crate::names::names_bare(ty, heads) {
        Some(Target::Wrapper)
    } else {
        None
    }
}

/// `ident`'s spelling without a raw prefix: `r#loop` → `loop`.
///
/// Generated names are built with `format!` and `Ident::new`, which panics on a `#`. Dropping the
/// prefix keeps names unique and deterministic: `r#loop` and `loop` cannot both be items of one
/// module.
pub fn unraw(ident: &Ident) -> String {
    syn::ext::IdentExt::unraw(ident).to_string()
}

/// Whether `path` changes meaning when its item is re-emitted in a deeper module. Only `super::`
/// and `self::` paths do. `::a::b` and `crate::` paths mean the same item at any depth.
pub fn path_is_depth_fragile(path: &Path) -> bool {
    path.leading_colon.is_none()
        && path
            .segments
            .first()
            .is_some_and(|seg| seg.ident == "super" || seg.ident == "self")
}

/// The fresh binding `reduce_pat` makes for a destructured parameter at position `ix`. The shared
/// minter gives both engines the same shape. The suffix avoids user names and is deterministic.
fn arg_ident(ix: usize) -> Ident {
    crate::arg_ident(ix, crate::get_random())
}

/// Insert `ty` as a type argument at `index` in the last segment of `path`.
///
/// `index` is the rank parameter's slot in the trait's declaration: the number of lifetime params.
/// A use site may elide its lifetime arguments (all or nothing), and in expression position it
/// almost always does. So the slot is `index` clamped to the leading lifetime arguments present
/// (0 when elided). Otherwise an elided list would panic, and `Tr::<u32>::f` on `trait Tr<'a, T>`
/// would put `u32` in the rank slot. The clamp also keeps the argument ahead of any
/// associated-type binding.
pub fn path_insert_type_arg(path: &mut Path, index: usize, ty: Type) {
    let last_seg = path.segments.last_mut().unwrap();
    let arg = GenericArgument::Type(ty);
    match &mut last_seg.arguments {
        PathArguments::None => {
            let mut args = Punctuated::new();
            // Nothing was written, so every lifetime is elided: the rank argument goes first.
            args.insert(0, arg);
            last_seg.arguments = PathArguments::AngleBracketed(AngleBracketedGenericArguments {
                colon2_token: None,
                lt_token: Default::default(),
                args,
                gt_token: Default::default(),
            });
        }
        PathArguments::AngleBracketed(ref mut angle_args) => {
            // Clamp to the lifetime arguments written here.
            let leading_lifetimes = angle_args
                .args
                .iter()
                .take_while(|a| matches!(a, GenericArgument::Lifetime(_)))
                .count();
            angle_args.args.insert(index.min(leading_lifetimes), arg);
        }
        // A `#[decycle]` trait used with `Fn(...)` sugar (`where B: Cb(usize) -> usize`) gets
        // here through `TraitReplacer`. There is no place for the `Rank` argument, so abort
        // with a clear error rather than emit a ranked path without it.
        PathArguments::Parenthesized(pa) => {
            abort!(pa, PARENTHESIZED_ARGS_MSG)
        }
    }
}

pub trait FnArgScheme {
    fn reduce_pat(&mut self, ix: usize);
    fn variable(&self) -> TokenStream;
}

impl FnArgScheme for FnArg {
    fn reduce_pat(&mut self, ix: usize) {
        if let FnArg::Typed(PatType { pat, .. }) = self {
            match pat.as_mut() {
                // Keep the ident and its `mut`, but drop `by_ref` and subpatterns: they bind
                // names that only make sense in the original body.
                Pat::Ident(pat_ident) => {
                    pat_ident.by_ref = None;
                    pat_ident.subpat = None;
                }
                _ => {
                    // Nonce-suffixed, so it cannot clash with a user parameter (E0415). The
                    // nonce is deterministic across compilations.
                    **pat = Pat::Ident(PatIdent {
                        ident: arg_ident(ix),
                        attrs: vec![],
                        by_ref: None,
                        mutability: None,
                        subpat: None,
                    });
                }
            }
        }
    }

    fn variable(&self) -> TokenStream {
        match self {
            FnArg::Typed(PatType { pat, .. }) => {
                let Pat::Ident(pat_ident) = pat.as_ref() else {
                    unreachable!("reduce_pat always leaves a bare Pat::Ident");
                };
                // Emit only the ident: `mut`, `by_ref` and subpatterns are not valid in a call.
                let ident = &pat_ident.ident;
                quote!(#ident)
            }
            FnArg::Receiver(Receiver { self_token, .. }) => {
                quote!(#self_token)
            }
        }
    }
}

pub trait PathArgumentsScheme {
    fn insert(&self, ix: usize, ty: Type) -> PathArguments;
}

impl PathArgumentsScheme for PathArguments {
    fn insert(&self, index: usize, ty: Type) -> PathArguments {
        match self {
            PathArguments::None => {
                assert_eq!(index, 0);
                PathArguments::AngleBracketed(AngleBracketedGenericArguments {
                    colon2_token: None,
                    lt_token: Default::default(),
                    args: core::iter::once(GenericArgument::Type(ty)).collect(),
                    gt_token: Default::default(),
                })
            }
            PathArguments::AngleBracketed(angle_args) => {
                let mut angle_args = angle_args.clone();
                angle_args.args.insert(index, GenericArgument::Type(ty));
                PathArguments::AngleBracketed(angle_args)
            }
            // Only a `#[decycle]` trait named with `Fn(...)` sugar (`impl FnLike(A) -> B for X`)
            // gets here. Report a compile error, not a panic.
            PathArguments::Parenthesized(pa) => {
                abort!(pa, PARENTHESIZED_ARGS_MSG)
            }
        }
    }
}

pub trait GenericsScheme {
    fn push_predicate(&self, predicate: WherePredicate) -> Self;
    fn insert(&self, index: usize, param: TypeParam) -> Self;
    fn impl_generics(&self) -> TokenStream;
    fn ty_generics(&self) -> PathArguments;
}

impl GenericsScheme for Generics {
    fn push_predicate(&self, predicate: WherePredicate) -> Self {
        let mut g = self.clone();
        g.make_where_clause().predicates.push(predicate);
        g
    }

    fn insert(&self, index: usize, param: TypeParam) -> Self {
        let mut generics = self.clone();
        generics.params.insert(index, GenericParam::Type(param));
        if generics.lt_token.is_none() && !generics.params.is_empty() {
            generics.lt_token = Some(Default::default());
            generics.gt_token = Some(Default::default());
        }
        generics
    }

    fn impl_generics(&self) -> TokenStream {
        let (impl_generics, _, _) = self.split_for_impl();
        quote!(#impl_generics)
    }

    fn ty_generics(&self) -> PathArguments {
        if self.lt_token.is_none() {
            PathArguments::None
        } else {
            let args: Punctuated<GenericArgument, Token![,]> = self
                .params
                .iter()
                .map(|param| match param {
                    GenericParam::Lifetime(lt) => GenericArgument::Lifetime(lt.lifetime.clone()),
                    GenericParam::Type(tp) => {
                        let ident = &tp.ident;
                        GenericArgument::Type(syn::parse_quote!(#ident))
                    }
                    GenericParam::Const(cp) => {
                        let ident = &cp.ident;
                        GenericArgument::Const(syn::parse_quote!(#ident))
                    }
                })
                .collect();
            PathArguments::AngleBracketed(AngleBracketedGenericArguments {
                colon2_token: None,
                lt_token: self.lt_token.unwrap_or_default(),
                args,
                gt_token: self.gt_token.unwrap_or_default(),
            })
        }
    }
}
