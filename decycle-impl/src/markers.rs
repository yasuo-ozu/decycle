//! A `#[decycle]` module's markers, as both engines take them. `take_marked` takes every marker
//! off traits, trait aliases and `use`s. Both engines reject, with the same errors, a marker on a
//! trait alias, a glob `#[decycle] use`, and a `#[decycle]` inside a nested module.

use crate::names::{use_leaves, UseLeaf};
use crate::unify::{Names, Params};
use proc_macro_error::abort;
use std::collections::HashSet;
use syn::visit::Visit;
use syn::{
    Attribute, Ident, Item, ItemMod, ItemTrait, ItemTraitAlias, ItemUse, TraitBound,
    TypeParamBound, UseTree, WherePredicate,
};

/// A marked item of a `#[decycle]` module, its markers taken.
pub(crate) enum Marked<'a> {
    /// `#[decycle] trait Tr { .. }`.
    Trait(&'a ItemTrait),
    /// `#[decycle] use path::{Tr, Other as O};`, with the names it routes.
    Use(&'a mut ItemUse, Vec<Ident>),
}

/// Take the `#[decycle]` markers off `items`' traits, trait aliases and `use`s, and return the
/// marked items in order. Every marker is taken and checked (an argument list is rejected). A
/// second marker, which a macro may add, means nothing more. A marked trait alias or glob `use` is
/// rejected at the item.
pub(crate) fn take_marked<'a>(items: &'a mut [Item], decycle_crate: &Ident) -> Vec<Marked<'a>> {
    let mut out = Vec::new();
    for item in items.iter_mut() {
        match item {
            Item::Trait(t) => {
                if take_markers(&mut t.attrs, decycle_crate) {
                    out.push(Marked::Trait(t));
                }
            }
            Item::TraitAlias(a) => {
                if take_markers(&mut a.attrs, decycle_crate) {
                    reject_trait_alias(a)
                }
            }
            Item::Use(u) => {
                if take_markers(&mut u.attrs, decycle_crate) {
                    let names = routed_use_names(&u.tree).into_iter().cloned().collect();
                    out.push(Marked::Use(u, names));
                }
            }
            _ => {}
        }
    }
    out
}

/// Remove every `#[decycle]` marker from `attrs`. Returns whether there was one.
fn take_markers(attrs: &mut Vec<Attribute>, decycle_crate: &Ident) -> bool {
    let before = attrs.len();
    attrs.retain(|a| !crate::is_decycle_attribute(a, decycle_crate));
    attrs.len() != before
}

/// Reject `#[decycle]` on a trait alias. An alias has no body to take part in a cycle.
fn reject_trait_alias(alias: &ItemTraitAlias) -> ! {
    abort!(&alias.ident, "#[decycle] is not supported on a trait alias")
}

/// The names a `#[decycle] use` routes, by local name, in source order. A glob names none, so it
/// cannot say which traits take part, and is rejected.
fn routed_use_names(tree: &UseTree) -> Vec<&Ident> {
    use_leaves(tree)
        .into_iter()
        .map(|leaf| match leaf {
            UseLeaf::Name(ident) | UseLeaf::Rename { local: ident, .. } => ident,
            UseLeaf::Glob(glob) => abort!(glob, "glob is not supported in #[decycle] use"),
        })
        .collect()
}

/// Reject a `#[decycle]` anywhere inside `module`, a module nested in a `#[decycle]` module. The
/// ranked engine re-emits items in modules of its own, where a nested marker would no longer mean
/// what it says. Neither engine reads a nested module's items.
pub(crate) fn check_submodule(module: &ItemMod, decycle_crate: &Ident) {
    struct Visitor<'a> {
        decycle_crate: &'a Ident,
    }
    impl<'ast> Visit<'ast> for Visitor<'_> {
        fn visit_attribute(&mut self, i: &'ast syn::Attribute) {
            if crate::is_decycle_attribute(i, self.decycle_crate) {
                abort!(&i, "#[decycle] is not supported in nested modules")
            }
            syn::visit::visit_attribute(self, i);
        }
    }
    Visitor { decycle_crate }.visit_item_mod(module);
}

/// `item` for the fallback emitted after the errors: each `where` predicate that names no generic
/// parameter of the impl (nor `Self`) loses its bounds on the traits in `routed`.
///
/// rustc proves such a global predicate where it is written, so on a cycle each one is an E0275
/// of its own. Without them the impls hold unconditionally, which is all the bodies need. Bounds
/// on generic parameters, which bodies rely on, stay.
pub(crate) fn quiet(mut item: Item, routed: &HashSet<Ident>) -> Item {
    let Item::Impl(im) = &mut item else {
        return item;
    };
    let params = Params::of(im);
    let Some(where_clause) = &mut im.generics.where_clause else {
        return item;
    };
    let predicates = std::mem::take(&mut where_clause.predicates);
    for mut pred in predicates {
        // Global: no `for<..>` binder, and no mention of one of the impl's parameters or `Self`.
        let names = Names::of_predicate(&pred);
        let global = !names.idents.contains("Self") && !params.mentioned_by(&names);
        if let WherePredicate::Type(pt) = &mut pred {
            if global && pt.lifetimes.is_none() {
                let bounds = std::mem::take(&mut pt.bounds);
                pt.bounds = bounds
                    .into_iter()
                    .filter(|b| !names_routed(b, routed))
                    .collect();
                if pt.bounds.is_empty() {
                    continue;
                }
            }
        }
        where_clause.predicates.push(pred);
    }
    if where_clause.predicates.is_empty() {
        im.generics.where_clause = None;
    }
    item
}

/// Whether a bound names a routed trait by its last segment, in any spelling. The fallback drops
/// a path-spelled opt-out (`crate::m::Loop`) too.
fn names_routed(bound: &TypeParamBound, routed: &HashSet<Ident>) -> bool {
    matches!(bound, TypeParamBound::Trait(TraitBound { path, .. })
        if path.segments.last().is_some_and(|seg| routed.contains(&seg.ident)))
}

/// `module` as given, for emitting next to an error that stops its engine before it runs: its
/// markers taken ([`without_markers`]), and each impl [`quiet`], so that the cycle, which nothing
/// broke, does not overflow (`E0275`) on top. Under `module = path` (`module_path`), its items are
/// also qualified and it gets the path check, as an engine emits them, so that an item with
/// `#[announce]` that uses bare names adds no error either.
#[doc(hidden)]
pub fn quiet_module(
    module: ItemMod,
    module_path: Option<&syn::Path>,
    decycle: &syn::Path,
) -> ItemMod {
    let routed = crate::analysis::module_routes(&module, decycle)
        .map(|(_, routed)| routed)
        .unwrap_or_default();
    let scope = module_path.map(|path| crate::module_path::ModuleScope::new(path, &module));
    let mut module = without_markers(module, decycle);
    for item in module.content.iter_mut().flat_map(|(_, items)| items) {
        let taken = std::mem::replace(item, Item::Verbatim(Default::default()));
        *item = quiet(taken, &routed);
    }
    if let Some(scope) = scope {
        scope.qualify_module(&mut module);
        if let Some((_, items)) = &mut module.content {
            items.push(Item::Verbatim(scope.path_check()));
        }
    }
    module
}

/// `module` with the `#[decycle]` markers taken off its direct items (traits, trait aliases, `use`s
/// and nested modules), for emitting it as given next to an error. Nothing is checked, so this
/// never aborts. Left on, each marker would add a "cannot find attribute `decycle`" error.
pub(crate) fn without_markers(mut module: ItemMod, decycle: &syn::Path) -> ItemMod {
    let decycle_crate = decycle.segments.first().map(|s| &s.ident);
    for item in module.content.iter_mut().flat_map(|(_, items)| items) {
        let attrs = match item {
            Item::Trait(ItemTrait { attrs, .. })
            | Item::TraitAlias(ItemTraitAlias { attrs, .. })
            | Item::Use(ItemUse { attrs, .. })
            | Item::Mod(ItemMod { attrs, .. }) => attrs,
            _ => continue,
        };
        attrs.retain(|a| !crate::names_decycle_attribute(a, decycle_crate));
    }
    module
}
