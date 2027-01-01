//! What a `#[decycle(full_resolve)]` module reads from the announcements of the items it uses: the
//! traits it works on, with their rules, and the announced types, with their impls.

use proc_macro2::{Ident, TokenStream};
use std::fmt;
use syn::spanned::Spanned;
use syn::{Item, ItemImpl, Path};

use crate::full_resolve::announced::{check_relative, check_relative_rules, parse_impls_meta};
pub use crate::full_resolve::rules::Rule;
use crate::full_resolve::rules::{ends_with, is_rules_meta, parse_rules};
use crate::full_resolve::Failure;
use crate::written::written;

/// The traits a module works on and the announced types it follows bounds through: what a
/// `#[decycle(full_resolve)]` module has once its announce chain ends.
///
/// [`read_announced`] reads it from the end of an announce chain that [`fetch_announced`] starts.
/// It can also be built by hand, with [`Announced::new`] or its fields.
#[derive(Clone, Default)]
pub struct Announced {
    /// The traits the module works on, with their rules.
    pub traits: Vec<AnnouncedTrait>,
    /// The announced types, with their impls.
    pub types: Vec<AnnouncedType>,
}

impl Announced {
    /// The data of `traits` and `types`.
    pub fn new(traits: Vec<AnnouncedTrait>, types: Vec<AnnouncedType>) -> Self {
        Announced { traits, types }
    }
}

impl fmt::Debug for Announced {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Announced")
            .field("traits", &self.traits)
            .field("types", &self.types)
            .finish()
    }
}

/// A trait a module works on: one of its own, or one it brings in.
#[derive(Clone)]
pub struct AnnouncedTrait {
    /// The name the module writes it by: the last segment of the path it is fetched by, or of a
    /// path the module lists it by.
    pub local: Ident,
    /// The name of its definition. The rules of the traits and the impls of announced types name a
    /// trait by a path that ends in this name, or in `local`.
    pub original: Ident,
    /// Its rules, from `decycle::rules(..)` ([`Rule::parse`]).
    pub rules: Vec<Rule>,
}

impl AnnouncedTrait {
    /// The trait the module names `local`, defined as `original`, with the rules `rules`.
    pub fn new(local: Ident, original: Ident, rules: Vec<Rule>) -> Self {
        AnnouncedTrait {
            local,
            original,
            rules,
        }
    }
}

impl fmt::Debug for AnnouncedTrait {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AnnouncedTrait")
            .field("local", &self.local.to_string())
            .field("original", &self.original.to_string())
            .field("rules", &self.rules)
            .finish()
    }
}

/// A struct, enum or union that another `#[decycle(full_resolve)]` module announces, with its
/// impls of that module's traits (`decycle::impls(..)`).
#[derive(Clone)]
pub struct AnnouncedType {
    /// The name the module writes it by: the last segment of the path it is fetched by.
    pub local: Ident,
    /// Its impls, as the announcing module wrote them: generics and bounds, no items. A `Self` in
    /// them is the type as the bound being followed names it.
    pub impls: Vec<ItemImpl>,
}

impl AnnouncedType {
    /// The type the module names `local`, with the impls `impls`.
    pub fn new(local: Ident, impls: Vec<ItemImpl>) -> Self {
        AnnouncedType { local, impls }
    }
}

impl fmt::Debug for AnnouncedType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let impls: Vec<String> = self.impls.iter().map(written).collect();
        f.debug_struct("AnnouncedType")
            .field("local", &self.local.to_string())
            .field("impls", &impls)
            .finish()
    }
}

/// Start the announce chain that fetches the definitions of `paths`, and ends in the
/// function-like proc macro `end`, with `rest` passed along. `end` receives them all, and reads
/// them with [`read_announced`]. Emit the tokens where `paths` and `end` resolve: each path is
/// invoked as a macro there (`path! { .. }`), which announce gives each announced item. With no
/// paths, `end` is invoked at once, with no definitions.
///
/// ```text
/// fetch_announced([parse_quote!(crate::defs::Tr), parse_quote!(crate::wraps::Wrap)],
///                 parse_quote!(::my_macros::__my_end), quote!(#module))
/// ```
pub fn fetch_announced(
    paths: impl IntoIterator<Item = Path>,
    end: Path,
    rest: TokenStream,
) -> TokenStream {
    let list: announce::format::ContList = paths
        .into_iter()
        .map(announce::format::Cont::bang)
        .chain(std::iter::once(announce::format::Cont::bang(end)))
        .collect();
    list.invoke(rest)
}

/// Read what an announce chain that [`fetch_announced`] started gives the macro it ends in: the
/// [`Announced`] data, and the tokens passed along (`rest`).
///
/// Each definition is read as a `#[decycle(full_resolve)]` module reads what its `#[decycle] use`
/// items name:
/// - a trait is an [`AnnouncedTrait`]: `local` the last segment of the path it is fetched by,
///   `original` the name of its definition, and `rules` from each `meta = decycle::rules(..)` of
///   its announcements;
/// - a struct, enum or union is an [`AnnouncedType`], with the impls that its
///   `#[decycle(full_resolve)]` module announces with it (`decycle::impls(..)`). One announced
///   without them is an error.
///
/// `own` are the traits of the module that are not fetched, its own `#[decycle]` traits, with
/// their rules. They come first in [`Announced::traits`], then the fetched ones, in the order of
/// the chain. The rules of the fetched traits and the impls of the types may reach the module's
/// `where` clauses, so a relative name in them is an error, as it is in a
/// `#[decycle(full_resolve)]` module: a name that is not absolute (`crate::`, `$crate::`, `::`),
/// a parameter, `Self`, a primitive type, a type or trait of the prelude, or a trait of `own` or
/// of the fetched ones. An error is at the path the definition is fetched by, and has any help
/// after its message.
pub fn read_announced(
    input: TokenStream,
    own: Vec<AnnouncedTrait>,
) -> syn::Result<(Announced, TokenStream)> {
    let input: announce::format::Input = syn::parse2(input)?;
    let announced = read_input(&input, own).map_err(Failure::into_syn)?;
    Ok((announced, input.rest))
}

/// [`read_announced`] of a parsed `input`, for the engine too.
pub(crate) fn read_input(
    input: &announce::format::Input,
    own: Vec<AnnouncedTrait>,
) -> Result<Announced, Failure> {
    let mut traits = own;
    // The traits fetched, by their index in `traits`, and the types, each with the span of the
    // path it is fetched by.
    let mut fetched = Vec::new();
    let mut types = Vec::new();
    for entry in input.entries_in_order() {
        let at = Spanned::span(&entry.key);
        let Some(local) = entry.key.path().segments.last().map(|s| s.ident.clone()) else {
            return Err(Failure::new(at, "decycle: empty path in `#[decycle] use`"));
        };
        match entry.item() {
            Ok(Item::Trait(item_trait)) => {
                let mut rules = Vec::new();
                for meta in entry.meta.iter().filter(|meta| is_rules_meta(&meta.path)) {
                    rules.extend(parse_rules(
                        meta.args.clone().unwrap_or_default(),
                        &item_trait.generics,
                    )?);
                }
                fetched.push((at, traits.len()));
                traits.push(AnnouncedTrait {
                    local,
                    original: item_trait.ident,
                    rules,
                });
            }
            Ok(Item::Struct(_) | Item::Enum(_) | Item::Union(_)) => {
                let Some(meta) = entry
                    .meta
                    .iter()
                    .find(|meta| ends_with(&meta.path, "impls"))
                else {
                    return Err(Failure::new(
                        at,
                        format!("decycle: `{}` is announced without its impls", local),
                    )
                    .help("announce the type in a `#[decycle(full_resolve)]` module, which adds its impls to the announcement; or give the traits rules for it with `decycle::rules(..)` and drop it from `#[decycle] use`"));
                };
                let impls = parse_impls_meta(meta.args.clone().unwrap_or_default(), at, &local)?;
                types.push((at, AnnouncedType { local, impls }));
            }
            _ => {
                return Err(Failure::new(
                    at,
                    format!(
                        "decycle: `#[decycle] use` in a `#[decycle(full_resolve)]` module brings in a trait, or a struct, enum or union announced by such a module, and `{}` is neither",
                        local
                    ),
                ))
            }
        }
    }
    let announced = Announced {
        traits,
        types: Vec::new(),
    };
    let is_working =
        |path: &Path| crate::full_resolve::solve::trait_named(&announced.traits, path).is_some();
    for &(at, ix) in &fetched {
        let t = &announced.traits[ix];
        check_relative_rules(&t.local, &t.rules, is_working, at)?;
    }
    for (at, ty) in &types {
        check_relative(&ty.local, &ty.impls, is_working, *at)?;
    }
    Ok(Announced {
        types: types.into_iter().map(|(_, ty)| ty).collect(),
        ..announced
    })
}
