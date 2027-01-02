//! The announcements of a `#[decycle(flatten_bounds)]` module: how it finds announce's attribute on
//! its items, the rules it reads from it, and the impls it adds to the announcement of a type
//! (`decycle::impls(..)`), which other modules read.

use proc_macro2::{Span, TokenStream, TokenTree};
use syn::parse::{ParseStream, Parser};
use syn::punctuated::Punctuated;
use syn::visit::Visit;
use syn::{
    Attribute, GenericParam, Ident, Item, ItemImpl, LitStr, Meta, Path, PathArguments, Token,
    TypePath,
};
use template_quote::quote;

use super::rules::Rule;
use super::solve::generics_predicates;
use super::Failure;

/// The version of the `decycle::impls(..)` format. A module reads only the impls written in the
/// same format.
pub(crate) const IMPLS_FORMAT: &str = "1";

/// How a module names announce's attribute: `announce`, `<x>::announce` with `<x>` being
/// `announce` (as in `announce::announce` or `decycle::announce::announce`), or a name the module
/// imports announce's attribute or crate as (`use decycle::announce::announce as ann;`). Inside
/// `cfg_attr` too. The paths are not resolved, so another crate's attribute named `announce` is
/// taken for it.
pub(crate) struct AnnounceNames {
    /// The names that the module's `use` items import an item named `announce` as.
    imported: Vec<Ident>,
}

impl AnnounceNames {
    pub(crate) fn new(items: &[Item]) -> Self {
        let mut imported = Vec::new();
        for item in items {
            if let Item::Use(item_use) = item {
                for leaf in crate::names::use_leaves(&item_use.tree) {
                    if let crate::names::UseLeaf::Rename { original, local } = leaf {
                        if original == "announce" {
                            imported.push(local.clone());
                        }
                    }
                }
            }
        }
        AnnounceNames { imported }
    }

    fn names(&self, path: &Path) -> bool {
        let mut segments: Vec<&Ident> = path.segments.iter().map(|seg| &seg.ident).collect();
        if segments.len() > 1 && segments[0] == "self" {
            segments.remove(0);
        }
        let named = |ident: &Ident| ident == "announce" || self.imported.contains(ident);
        match segments.as_slice() {
            [one] => path.leading_colon.is_none() && named(one),
            [.., krate, last] => *last == "announce" && named(krate),
            [] => false,
        }
    }

    fn find(&self, meta: &Meta) -> bool {
        self.names(meta.path())
            || cfg_attr_parts(meta).is_some_and(|(_, metas)| metas.iter().any(|m| self.find(m)))
    }

    /// Whether an item with `attrs` is announced.
    pub(crate) fn is_announced(&self, attrs: &[Attribute]) -> bool {
        attrs.iter().any(|attr| self.find(&attr.meta))
    }

    /// Add `meta = <add>` to every announcement in `attrs`, also inside `cfg_attr`: a `cfg` may
    /// remove any of them, and announce merges the ones that stay.
    pub(crate) fn add_meta(&self, attrs: &mut [Attribute], add: &TokenStream) {
        for attr in attrs {
            self.add_meta_to(&mut attr.meta, add);
        }
    }

    fn add_meta_to(&self, meta: &mut Meta, add: &TokenStream) -> bool {
        if self.names(meta.path()) {
            let path = meta.path().clone();
            match &*meta {
                Meta::Path(_) => *meta = syn::parse_quote!(#path(meta = #add)),
                Meta::List(list) => {
                    let options = &list.tokens;
                    *meta = syn::parse_quote!(#path(meta = #add, #options));
                }
                Meta::NameValue(_) => return false,
            }
            return true;
        }
        let Some((predicate, mut metas)) = cfg_attr_parts(meta) else {
            return false;
        };
        let added = metas
            .iter_mut()
            .fold(false, |added, meta| self.add_meta_to(meta, add) | added);
        if added {
            *meta = syn::parse_quote!(cfg_attr(#predicate, #metas));
        }
        added
    }

    /// The arguments of each `meta = decycle::rules(..)` of the announcements in `attrs` (not
    /// inside `cfg_attr`).
    pub(crate) fn rules(&self, attrs: &[Attribute]) -> Vec<TokenStream> {
        let mut out = Vec::new();
        for attr in attrs {
            if let Meta::List(list) = &attr.meta {
                if self.names(&list.path) {
                    out.extend(rules_options(list.tokens.clone()));
                }
            }
        }
        out
    }
}

/// The arguments of each `meta = <path ending in decycle::rules>(..)` among the options of an
/// announcement.
fn rules_options(options: TokenStream) -> Vec<TokenStream> {
    let parser = |input: ParseStream| {
        let mut out = Vec::new();
        while !input.is_empty() {
            let fork = input.fork();
            let is_meta = fork.parse::<Ident>().is_ok_and(|i| i == "meta") && fork.peek(Token![=]);
            if is_meta {
                input.parse::<Ident>()?;
                input.parse::<Token![=]>()?;
                let path = Path::parse_mod_style(input)?;
                if input.peek(syn::token::Paren) {
                    let content;
                    syn::parenthesized!(content in input);
                    let args: TokenStream = content.parse()?;
                    if super::rules::is_rules_meta(&path) {
                        out.push(args);
                    }
                }
            }
            // The rest of the option.
            while !input.is_empty() && !input.peek(Token![,]) {
                input.parse::<TokenTree>()?;
            }
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
        }
        Ok(out)
    };
    parser.parse2(options).unwrap_or_default()
}

/// The predicate and the attributes of `cfg_attr(<predicate>, <attributes>)`.
pub(crate) fn cfg_attr_parts(meta: &Meta) -> Option<(Meta, Punctuated<Meta, Token![,]>)> {
    if !meta.path().is_ident("cfg_attr") {
        return None;
    }
    meta.require_list()
        .ok()?
        .parse_args_with(|input: ParseStream| {
            let predicate = input.parse()?;
            input.parse::<Token![,]>()?;
            Ok((predicate, Punctuated::parse_terminated(input)?))
        })
        .ok()
}

/// The `META` element that carries `impls`, the impls of an announced type:
/// `decycle::impls("<format>", impl<..> Tr for Ty<..> where .. {} ...)`. The impls keep their
/// generics and bounds, and lose their attributes and items.
pub(crate) fn impls_meta(impls: &[ItemImpl]) -> TokenStream {
    let heads = impls.iter().map(|im| {
        let mut head = im.clone();
        head.attrs.clear();
        head.items.clear();
        head.defaultness = None;
        head.unsafety = None;
        head
    });
    let format = IMPLS_FORMAT;
    quote! { decycle::impls(#format, #(#heads)*) }
}

/// The impls in the arguments of a `decycle::impls(..)` `META` element. An error is at `at`, the
/// `#[decycle] use` of the type.
pub(crate) fn parse_impls_meta(
    args: TokenStream,
    at: Span,
    name: &Ident,
) -> Result<Vec<ItemImpl>, Failure> {
    let parser = |input: ParseStream| {
        let format: LitStr = input.parse()?;
        input.parse::<Token![,]>()?;
        let mut impls = Vec::new();
        while !input.is_empty() {
            impls.push(input.parse::<ItemImpl>()?);
        }
        Ok((format, impls))
    };
    let (format, impls) = parser.parse2(args).map_err(|e| {
        Failure::new(
            at,
            format!(
                "decycle: cannot read the impls announced with `{}`: {}",
                name, e
            ),
        )
    })?;
    if format.value() != IMPLS_FORMAT {
        return Err(Failure::new(
            at,
            format!(
                "decycle: `{}` is announced by another version of decycle (impls format `{}`; this one reads `{}`)",
                name,
                format.value(),
                IMPLS_FORMAT
            ),
        ));
    }
    Ok(impls)
}

/// The primitive types and the types of the prelude, which the impls of an announced type may name
/// by their names.
const PRELUDE_TYPES: &[&str] = &[
    "bool", "char", "str", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64",
    "i128", "isize", "f32", "f64", "Box", "Option", "Result", "String", "Vec",
];

/// The traits of the prelude (of the 2021 edition), which the impls of an announced type may name by
/// their names.
const PRELUDE_TRAITS: &[&str] = &[
    "Copy",
    "Send",
    "Sized",
    "Sync",
    "Unpin",
    "Drop",
    "Fn",
    "FnMut",
    "FnOnce",
    "Clone",
    "Default",
    "Eq",
    "Ord",
    "PartialEq",
    "PartialOrd",
    "Iterator",
    "IntoIterator",
    "DoubleEndedIterator",
    "ExactSizeIterator",
    "Extend",
    "AsMut",
    "AsRef",
    "From",
    "Into",
    "ToOwned",
    "ToString",
    "TryFrom",
    "TryInto",
    "FromIterator",
];

/// The paths of the types, and of the traits, that a part of an impl names. The expressions in it
/// (array lengths, const arguments) are not read.
#[derive(Default)]
struct Paths {
    types: Vec<Path>,
    traits: Vec<Path>,
}

impl<'ast> Visit<'ast> for Paths {
    fn visit_type_path(&mut self, type_path: &'ast TypePath) {
        match &type_path.qself {
            // `<T as Tr>::X`: `T`, and the trait.
            Some(qself) => {
                self.visit_type(&qself.ty);
                if qself.position > 0 {
                    let mut tr = type_path.path.clone();
                    tr.segments = tr.segments.into_iter().take(qself.position).collect();
                    self.traits.push(tr);
                }
            }
            None => {
                self.types.push(type_path.path.clone());
                syn::visit::visit_path(self, &type_path.path);
            }
        }
    }
    fn visit_trait_bound(&mut self, bound: &'ast syn::TraitBound) {
        self.traits.push(bound.path.clone());
        syn::visit::visit_path(self, &bound.path);
    }
    fn visit_expr(&mut self, _: &'ast syn::Expr) {}
}

/// Whether `path` is absolute: `::x`, `crate::x` or `$crate::x`.
fn is_absolute(path: &Path) -> bool {
    let first = &path.segments[0].ident;
    path.leading_colon.is_some() || first == "$crate" || first == "crate"
}

/// The first path of `paths` that resolves only where it is written: a type other than a
/// parameter (`is_param`), `Self` or a primitive or prelude type, or a trait other than one this
/// module works on (`is_working`, which it names its own way) or a trait of the prelude. Absolute
/// paths are fine.
fn first_relative<'p>(
    paths: &'p Paths,
    is_param: &dyn Fn(&Ident) -> bool,
    is_working: &dyn Fn(&Path) -> bool,
) -> Option<&'p Path> {
    let relative_type = paths.types.iter().find(|path| {
        let first = &path.segments[0].ident;
        !(is_absolute(path)
            || first == "Self"
            || is_param(first)
            || (path.segments.len() == 1 && PRELUDE_TYPES.iter().any(|n| first == n)))
    });
    relative_type.or_else(|| {
        paths.traits.iter().find(|path| {
            let first = &path.segments[0].ident;
            !(is_absolute(path)
                || is_working(path)
                || (path.segments.len() == 1 && PRELUDE_TRAITS.iter().any(|n| first == n)))
        })
    })
}

/// `path` without arguments, for a message.
fn bare(path: &Path) -> String {
    let mut bare = path.clone();
    for segment in bare.segments.iter_mut() {
        segment.arguments = PathArguments::None;
    }
    super::solve::display(&bare)
}

/// Check the impls of the announced type `name`, as another module wrote them, before the module
/// reads them. Their bounds may reach the `where` clauses of this module, so a relative name in
/// them resolves only in the module that announced them, and this module cannot follow it: an
/// error at `at`. That is a type in the arguments of the self type or of the trait, or in a bound,
/// or a trait (other than one this module works on, `is_working`, which it names its own way). The
/// arguments are compared with those of the bounds by their names, so a relative name there could
/// match another type of the same name. Fine are a parameter of the impl, `Self`, a primitive
/// type, a type or trait of the prelude, and `crate::`, `$crate::` and `::` paths.
pub(crate) fn check_relative(
    name: &Ident,
    impls: &[ItemImpl],
    is_working: impl Fn(&Path) -> bool,
    at: Span,
) -> Result<(), Failure> {
    for im in impls {
        let Some((_, trait_path, _)) = &im.trait_ else {
            continue;
        };
        if !is_working(trait_path) {
            continue;
        }
        let is_param = |ident: &Ident| {
            im.generics.params.iter().any(|param| match param {
                GenericParam::Type(t) => t.ident == *ident,
                GenericParam::Const(c) => c.ident == *ident,
                GenericParam::Lifetime(_) => false,
            })
        };
        let mut paths = Paths::default();
        if let syn::Type::Path(TypePath { path, .. }) = &*im.self_ty {
            for segment in &path.segments {
                paths.visit_path_arguments(&segment.arguments);
            }
        }
        // The arguments of the trait are compared with those of the bound, by their names.
        for segment in &trait_path.segments {
            paths.visit_path_arguments(&segment.arguments);
        }
        for pred in generics_predicates(&im.generics) {
            paths.visit_where_predicate(&pred);
        }
        if let Some(path) = first_relative(&paths, &is_param, &is_working) {
            return Err(Failure::new(
                at,
                format!(
                    "decycle: `{}`, in the impls announced with `{}`, is a relative path, which resolves only in the module that announces them: this module cannot follow it",
                    bare(path),
                    name
                ),
            )
            .help("write it by its absolute path in the impls (`::core::fmt::Debug`, `crate::m::Helper`), or give the `#[decycle(flatten_bounds)]` module that announces them `module = crate::path::to::module`, which writes its own types and traits by their absolute paths"));
        }
    }
    Ok(())
}

/// Check the rules of the trait `name`, which a `#[decycle] use` at `at` brought in, as
/// [`check_relative`] checks announced impls. Their predicates may reach the `where` clauses of
/// this module, so a relative name in them resolves only where the trait is defined. Fine are the
/// metavariables and the parameters of the trait, primitive types, the types and traits of the
/// prelude, the traits this module works on, and `crate::`, `$crate::` and `::` paths. The pattern
/// is not checked: it is only compared with the bounds.
pub(crate) fn check_relative_rules(
    name: &Ident,
    rules: &[Rule],
    is_working: impl Fn(&Path) -> bool,
    at: Span,
) -> Result<(), Failure> {
    for rule in rules {
        let mut paths = Paths::default();
        for pred in &rule.preds {
            paths.visit_where_predicate(&pred.to_predicate());
        }
        for side in &rule.sides {
            paths.visit_where_predicate(side);
        }
        let is_param = |ident: &Ident| rule.params.names.contains(&ident.to_string());
        if let Some(path) = first_relative(&paths, &is_param, &is_working) {
            return Err(Failure::new(
                at,
                format!(
                    "decycle: `{}`, in the rules of `{}`, is a relative path, which resolves only where the trait is defined: this module cannot follow it",
                    bare(path),
                    name
                ),
            )
            .help("write it by its absolute path in the rule (`crate::defs::Helper`, `::core::fmt::Debug`)"));
        }
    }
    Ok(())
}
