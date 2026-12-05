use proc_macro2::TokenStream;
use proc_macro_error::*;
use syn::punctuated::Punctuated;
use syn::*;
use template_quote::quote;

/// Error for a `#[decycle]` trait named with `Fn(...)` sugar (`where B: Cb(usize) -> usize`): the
/// ranked rewrite must add a `Rank` argument, which parenthesized arguments cannot carry.
const PARENTHESIZED_ARGS_MSG: &str =
    "unsupported parenthesized generic arguments on a #[decycle] trait";

/// The head (outermost path) ident of a type: `Box` for `Box<Stmt>`, `Stmt` for `Stmt<S>`.
/// `None` for a non-path type (`&Stmt`, `(A, B)`) or a `<T as Tr>::X` qself.
pub fn type_head_ident(ty: &Type) -> Option<Ident> {
    match ty {
        Type::Path(TypePath { qself: None, path }) => path.segments.last().map(|s| s.ident.clone()),
        _ => None,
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
