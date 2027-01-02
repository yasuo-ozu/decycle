//! What a `#[decycle(flatten_bounds)]` module reads from the announcements of the items it uses:
//! the traits it works on, with their rules, and the announced types, with their impls.

use proc_macro2::{Ident, TokenStream};
use std::collections::HashSet;
use std::fmt;
use syn::spanned::Spanned;
use syn::{Item, ItemImpl, Path};

use super::{Graph, PathKey};

use crate::flatten_bounds::announced::{check_relative, check_relative_rules, parse_impls_meta};
pub use crate::flatten_bounds::rules::Rule;
use crate::flatten_bounds::rules::{ends_with, is_rules_meta, parse_rules};
use crate::flatten_bounds::Failure;
use crate::written::written;

/// The traits a module works on and the announced types it follows bounds through: what a
/// `#[decycle(flatten_bounds)]` module has once its announce chain ends.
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

/// A struct, enum or union that another `#[decycle(flatten_bounds)]` module announces, with its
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
/// Each definition is read as a `#[decycle(flatten_bounds)]` module reads what its `#[decycle] use`
/// items name:
/// - a trait is an [`AnnouncedTrait`]: `local` the last segment of the path it is fetched by,
///   `original` the name of its definition, and `rules` from each `meta = decycle::rules(..)` of
///   its announcements;
/// - a struct, enum or union is an [`AnnouncedType`], with the impls that its
///   `#[decycle(flatten_bounds)]` module announces with it (`decycle::impls(..)`). One announced
///   without them is an error.
///
/// `own` are the traits of the module that are not fetched, its own `#[decycle]` traits, with
/// their rules. They come first in [`Announced::traits`], then the fetched ones, in the order of
/// the chain. The rules of the fetched traits and the impls of the types may reach the module's
/// `where` clauses, so a relative name in them is an error, as it is in a
/// `#[decycle(flatten_bounds)]` module: a name that is not absolute (`crate::`, `$crate::`, `::`),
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
                    .help("announce the type in a `#[decycle(flatten_bounds)]` module, which adds its impls to the announcement; or give the traits rules for it with `decycle::rules(..)` and drop it from `#[decycle] use`"));
                };
                let impls = parse_impls_meta(meta.args.clone().unwrap_or_default(), at, &local)?;
                types.push((at, AnnouncedType { local, impls }));
            }
            _ => {
                return Err(Failure::new(
                    at,
                    format!(
                        "decycle: `#[decycle] use` in a `#[decycle(flatten_bounds)]` module brings in a trait, or a struct, enum or union announced by such a module, and `{}` is neither",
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
        |path: &Path| crate::flatten_bounds::solve::trait_named(&announced.traits, path).is_some();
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

/// The obligation graph of `items` for the traits in `traits`, with each bound followed through
/// the impls of `items`, the rules of the traits and the impls of the announced types of
/// `announced`, the way `#[decycle(flatten_bounds)]` follows it, in place of the `peel` of
/// [`analyze_items`](super::analyze_items).
///
/// The graph has the nodes and edges of [`analyze_items`](super::analyze_items), read the same
/// way: one `in_module = true` node for each impl of a listed trait for a path type, in item
/// order, with its premises in the where clause of its `generics`, and `in_module = false` nodes
/// for the obligations its where bounds lead to. Paths are compared as written, `Self` in a bound
/// is the impl's type, a bound under one `for<..>` holds it in
/// [`binder`](super::ObligationNode::binder) (its lifetimes fixed names), and within one impl one
/// obligation (`binder`, `ty` and `trait_path`) is one node. Nothing is peeled.
///
/// # Following a bound
///
/// Each where bound of an impl, on a listed trait, is followed, and what it leads to after it:
///
/// - through the impls of `items` whose headers it reaches, as in `analyze_items` (the same type
///   and trait as [`PathKey`]s, and headers that unify): an edge to the `in_module = true` node of
///   each. The one that it matches one way (the bound an instance of the header) fills in the
///   impl's predicates, with the impl's parameters put in from the match: `Wrap<Stmt>: Tr`
///   reaching `impl<T: Tr> Tr for Wrap<T>` also has an edge to `Stmt: Tr`, which reaches `Stmt`'s
///   node. An impl with no generic parameters fills in nothing: its node has the edges. Neither
///   does one whose header only unifies with the bound (a more general bound, `A: Tr<V>` toward
///   `impl<T> Tr<Vec<T>> for A`), which gets just the edge: what the bound needs is not known;
/// - else through the first impl of `items` with no node (its self type is not a path:
///   `impl<A: Tr, B: Tr> Tr for (A, B)`, `impl<T: Tr> Tr for &T`), then the first rule of its trait
///   ([`AnnouncedTrait::rules`]), then the first impl of an announced type
///   ([`AnnouncedType::impls`]) that matches it, which fill in their predicates the same way, and
///   have no node. So a bound on a type that is not a path (`[Stmt; 2]: Tr`, `(Stmt, u8): Tr`) is
///   followed through the impls and rules that match it.
///
/// A filled-in predicate that something matches is an `in_module = false` node too, with the
/// edges that match gives it. One that nothing matches, or that names another trait
/// (`Stmt: Clone`, from `impl<T: Clone> Tr for Wrap<T>`), is a leaf: it goes in the where clause of
/// the `generics` of the `in_module = false` node that needs it, with the lifetime bounds of the
/// impl or rule that fills it in. So the where clause of an `in_module = false` node holds the
/// leaves its resolution needs, and is empty when there are none, where `analyze_items` leaves it
/// `None`. The implicit `T: Sized` of each parameter of a filled-in impl and of each type
/// metavariable of a rule is a leaf too, left out where it holds whatever the parameters are (on
/// a reference, a primitive or standard
/// container, a sized type of `items`, a sized parameter of the impl). A where bound that nothing
/// matches is a premise of its impl, as in `analyze_items`.
///
/// These are not followed, and are leaves or premises: a bound on another trait, one under two
/// `for<..>`, and one on an associated type (`T::Out`, `<T as Tr>::Out`). One with an
/// associated-type constraint (`Tr<Out = u8>`) is followed as its trait bound. A predicate under a
/// `for<..>` of the bound it fills in, and that names one of its lifetimes, is under it too
/// (`for<'r> &'r u8: Clone`). Only where bounds are read: an inline bound stays in the node's
/// `generics`, as in `analyze_items`.
///
/// The where clause of an `in_module = false` node is `None` when what it needs is not known: when
/// it is more general than the impl it reaches (above), when it has an associated-type constraint,
/// which a rewrite would lose, and when what proves it has a predicate that cannot be written in
/// the impl's terms, and is left out. Such a predicate is a bound on `T::Out` once `T` is a
/// concrete type (`Stmt<S>::Out` is ambiguous), on `Self::Out` of another impl with parameters,
/// and a lifetime bound on a lifetime of the bound's `for<..>`. An impl with no parameters states
/// its own as facts with no parameters, which rustc checks there: those are left out, and do not
/// make a node unknown. `flatten_bounds::process_module_with_graph` rejects a cycle through an
/// unknown node that the impls of the module do not explain.
///
/// An `in_module = false` node is trimmed as in `analyze_items`: one with no binder and no
/// leaves, whose only edge goes to an `in_module = true` node with the same `ty` and `trait_path`,
/// token for token, gives that node its place. A filled-in `Stmt: Tr` toward `impl Tr for Stmt`
/// is such a node, and the edge goes to `Stmt`'s node.
///
/// # Traits
///
/// The rules of an [`AnnouncedTrait`] are read for a listed path that ends in its
/// [`local`](AnnouncedTrait::local) name. A listed trait with no entry in `announced` has no
/// rules. Rules and announced impls name a trait by a path that ends in the name of its definition
/// ([`original`](AnnouncedTrait::original)) or in `local`, as in `#[decycle(flatten_bounds)]`. A
/// predicate they fill in names it by the shortest listed path that ends in `local` (then the
/// first as written), and a trait that no listed path ends in is not followed.
///
/// # Errors
///
/// As in `#[decycle(flatten_bounds)]`: a bound that comes back on a bigger type each time
/// (`G<T>` needs `G<W<T>>`) is an error at that type, and so are the bounds of one impl that reach
/// more than 1000 obligations, at the impl's self type. A bound that two impls of `items` match
/// one way is an error at its type: without `#[cfg]`, rustc rejects the two (`E0119`), and the
/// graph is built without evaluating `#[cfg]`, so which one exists is not known. Evaluate the
/// `#[cfg]`s first, and give it the impls that exist.
pub fn analyze_announced<'a>(
    items: impl IntoIterator<Item = &'a Item>,
    traits: &HashSet<PathKey>,
    announced: &Announced,
) -> syn::Result<Graph> {
    let items: Vec<&Item> = items.into_iter().collect();
    crate::flatten_bounds::graph::analyze(&items, traits, announced).map_err(Failure::into_syn)
}
