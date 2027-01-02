#[cfg(feature = "unroll_traits")]
use std::collections::HashMap;
#[cfg(feature = "unroll_traits")]
use syn::visit_mut::VisitMut;
use syn::*;

// ===== The obligation graph: `analyze_items` and `analyze_announced` for macro authors, and the one
// `growth` reads =====
pub mod analysis;

// ===== The `unroll_traits` engine (the default, behind the `unroll_traits` feature) =====
// Its module keeps its old name, `ranked`. An engine behind a feature has its module, its root
// re-exports, and the root items only it uses (marked `#[cfg(feature = "unroll_traits")]` below)
// under the feature.
#[cfg(feature = "unroll_traits")]
pub mod ranked;
// Root re-exports for `decycle-macro`, and the internal `crate::finalize` / `crate::helper` paths.
#[cfg(feature = "unroll_traits")]
#[doc(hidden)]
pub use ranked::finalize;
#[cfg(feature = "unroll_traits")]
pub(crate) use ranked::helper;
#[cfg(feature = "unroll_traits")]
#[doc(hidden)]
pub use ranked::{process_module, process_module_at};

// The checks of a trait alone, which `decycle::check` and the `unroll_traits` and `wrap_types`
// engines run.
mod check;
#[doc(hidden)]
pub use check::{check_trait, check_trait_structural};

// ===== The `wrap_types` engine (`#[decycle(wrap_types)]`), always compiled =====
// Its module keeps its old name, `structural`.
pub mod structural;
// Root re-exports for `decycle-macro`.
#[doc(hidden)]
pub use structural::{
    process_module as process_module_structural, process_module_at as process_module_structural_at,
};

// ===== The `flatten_bounds` engine (`#[decycle(flatten_bounds)]`), behind the `flatten_bounds`
// feature =====
// Like the `unroll_traits` engine: its module, its root re-exports, and the root items only it uses
// are under the feature. So is the announce-data part of `analysis` (`analyze_announced`), which is
// built on it.
#[cfg(feature = "flatten_bounds")]
pub mod flatten_bounds;
// Root re-exports for `decycle-macro`.
#[cfg(feature = "flatten_bounds")]
#[doc(hidden)]
pub use flatten_bounds::{
    callback as flatten_bounds_callback, process_module as process_module_flatten_bounds,
    process_module_at as process_module_flatten_bounds_at,
};

// Shared by the engines from here on.
// Rendering `syn::Generics` as tokens.
mod generics_fmt;
// The small directed graphs that a module's cycles are read from.
mod graph;
// How a module names its own items (bare or `self::`).
mod names;
// Rejects a cyclic method that calls itself at a growing type (`S`, then `&mut S`, ...).
mod growth;
// The checks of a module's `#[decycle]` markers.
mod markers;
// For `decycle-macro`: the module to emit next to an error that stops its engine.
#[doc(hidden)]
pub use markers::quiet_module;
// Carrying a cycle's premises along its bounds, across traits.
mod premise_flow;
// Matching an impl header against a bound or an obligation, and substituting the match.
mod unify;
// `#[decycle(module = path)]`: qualifying the items emitted as written, and checking the path.
mod module_path;
// Tokens printed as written (`crate::m::Tr<A>`), for messages.
mod written;
// For `decycle-macro`, which reports an invalid `module = path` after expanding without it.
#[doc(hidden)]
pub use module_path::{module_path_error, ModulePathError};

/// The error of the `unroll_traits` and flatten-bounds engines for a `#[decycle]` module with no
/// `#[decycle]` trait or `use`: nothing marks a cycle participant.
#[cfg(any(feature = "unroll_traits", feature = "flatten_bounds"))]
pub(crate) const NO_DECYCLE_TRAITS_MSG: &str =
    "cannot detect traits nor `use` statement annotated with #[decycle]";

pub use proc_macro_error;

#[cfg(feature = "unroll_traits")]
#[derive(Clone)]
struct GenericRenamer {
    pub(crate) lifetime_renames: HashMap<String, Lifetime>,
    pub(crate) ident_renames: HashMap<String, Ident>,
}

#[cfg(feature = "unroll_traits")]
impl VisitMut for GenericRenamer {
    fn visit_lifetime_mut(&mut self, lt: &mut Lifetime) {
        if let Some(new) = self.lifetime_renames.get(&lt.ident.to_string()) {
            *lt = new.clone();
            return;
        }
        syn::visit_mut::visit_lifetime_mut(self, lt);
    }

    fn visit_type_mut(&mut self, ty: &mut Type) {
        if let Type::Path(tp) = ty {
            self.rename_path(&tp.qself, &mut tp.path);
        }
        syn::visit_mut::visit_type_mut(self, ty);
    }

    fn visit_expr_mut(&mut self, expr: &mut Expr) {
        if let Expr::Path(ep) = expr {
            self.rename_path(&ep.qself, &mut ep.path);
        }
        syn::visit_mut::visit_expr_mut(self, expr);
    }
}

#[cfg(feature = "unroll_traits")]
impl GenericRenamer {
    /// Rename `path` when it is a single argument-less segment naming a renamed parameter.
    fn rename_path(&self, qself: &Option<QSelf>, path: &mut Path) {
        if qself.is_none() && path.segments.len() == 1 && path.segments[0].arguments.is_none() {
            if let Some(new) = self.ident_renames.get(&path.segments[0].ident.to_string()) {
                path.segments[0].ident = new.clone();
            }
        }
    }
}

#[cfg(feature = "unroll_traits")]
pub(crate) fn randomize_impl_generics(
    generics: &mut Generics,
    random_suffix: u64,
) -> GenericRenamer {
    let mut lifetime_renames: HashMap<String, Lifetime> = HashMap::new();
    let mut ident_renames: HashMap<String, Ident> = HashMap::new();

    for param in &mut generics.params {
        match param {
            GenericParam::Lifetime(lt) => {
                let old = lt.lifetime.clone();
                let new_name = format!("'{}{}", old.ident, random_suffix);
                let new = Lifetime::new(&new_name, old.span());
                lt.lifetime = new.clone();
                lifetime_renames.insert(old.ident.to_string(), new);
            }
            GenericParam::Type(TypeParam { ident, .. })
            | GenericParam::Const(ConstParam { ident, .. }) => {
                let new = Ident::new(&format!("{}{}", ident, random_suffix), ident.span());
                ident_renames.insert(ident.to_string(), new.clone());
                *ident = new;
            }
        }
    }

    let mut renamer = GenericRenamer {
        lifetime_renames,
        ident_renames,
    };
    renamer.visit_generics_mut(generics);
    renamer
}

/// Whether `attr`'s path names decycle: bare `#[decycle]`, or `#[<crate>::decycle]` where
/// `<crate>` is `decycle` or `decycle_crate` (the first segment of the `decycle = …` argument).
/// With `None`, any `<crate>` matches: `decycle-macro` uses that before it has parsed the
/// arguments.
///
/// The user's `Cargo.toml` is not read, so a renamed dependency must be named with
/// `#[decycle(decycle = ::my_rename)]`.
///
/// Arguments are not checked here. Code that acts on a marker uses `is_decycle_attribute`, which
/// rejects them. This predicate is for code that only reads a module (`analysis`, `growth`,
/// `decycle-macro`) and must not abort; `analysis`'s unit tests run outside a `#[proc_macro_error]`
/// entry point.
#[doc(hidden)]
pub fn names_decycle_attribute(attr: &Attribute, decycle_crate: Option<&Ident>) -> bool {
    let path = attr.path();
    path.is_ident("decycle")
        || (path.segments.len() == 2
            && decycle_crate.map_or(true, |name| {
                path.segments[0].ident == "decycle" || path.segments[0].ident == *name
            })
            && path.segments[1].ident == "decycle")
}

/// Whether `attr` is a `#[decycle]` marker on an inner item (a trait, a trait alias, a `use`, a
/// nested module). Aborts if it has arguments: every option belongs on the enclosing `mod`, and
/// ignoring them would, for example, give the ranked engine to a user who wrote
/// `#[decycle(structural)]` on an inner trait. An empty list, `#[decycle()]`, is accepted.
///
/// The check is in this predicate so that every marker scan of both engines gets it.
fn is_decycle_attribute(attr: &Attribute, decycle_crate: &Ident) -> bool {
    if !names_decycle_attribute(attr, Some(decycle_crate)) {
        return false;
    }
    use syn::spanned::Spanned;
    match &attr.meta {
        Meta::Path(_) => {}
        Meta::List(list) if list.tokens.is_empty() => {}
        Meta::List(list) => reject_inner_decycle_args(list.tokens.span()),
        Meta::NameValue(nv) => reject_inner_decycle_args(nv.value.span()),
    }
    true
}

/// The abort for [`is_decycle_attribute`].
fn reject_inner_decycle_args(args: proc_macro2::Span) -> ! {
    proc_macro_error::abort!(
        args,
        "#[decycle] takes no arguments on an item inside a #[decycle] module";
        hint = "engine options (`unroll_traits`, `wrap_types`, `flatten_bounds`, `recurse_level`, `support_infinite_cycle`) belong on the enclosing `#[decycle] mod`"
    )
}

#[cfg(any(feature = "unroll_traits", feature = "flatten_bounds"))]
fn ident_to_path(ident: &Ident) -> Path {
    Path {
        leading_colon: None,
        segments: core::iter::once(PathSegment {
            ident: ident.clone(),
            arguments: PathArguments::None,
        })
        .collect(),
    }
}

/// The attributes of a trait-method impl to put on every generated copy of the method (the
/// delegating shim, each ranked copy, the floor, the re-entry fn, the structural `__run`).
/// `#[track_caller]` must be on every frame for `Location::caller()` to see the real call site,
/// and a lint level must cover the copy that holds the user's body. `#[inline]`, `#[cold]` and
/// `#[must_use]` are hints. `cfg`, `cfg_attr`, `derive`, `doc` and attribute macros are left out:
/// copying them would run them twice or duplicate items.
pub(crate) fn propagated_method_attrs(attrs: &[Attribute]) -> Vec<Attribute> {
    attrs
        .iter()
        .filter(|a| {
            let p = a.path();
            p.is_ident("track_caller")
                || p.is_ident("inline")
                || p.is_ident("cold")
                || p.is_ident("allow")
                || p.is_ident("warn")
                || p.is_ident("deny")
                || p.is_ident("forbid")
                || p.is_ident("must_use")
        })
        .cloned()
        .collect()
}

/// The `#[cfg(..)]` and `#[cfg_attr(..)]` attributes of an item. A proc macro cannot evaluate
/// them, so they are copied onto every item generated from that item. The generated items are
/// then removed together with it.
pub(crate) fn extract_cfg_attrs(attrs: &[Attribute]) -> Vec<Attribute> {
    attrs
        .iter()
        .filter(|a| a.path().is_ident("cfg") || a.path().is_ident("cfg_attr"))
        .cloned()
        .collect()
}

/// Symbol attributes: `#[no_mangle]`, `#[export_name]`, `#[link_section]`. They define a fixed
/// symbol, so they must be on exactly one copy of a method: the callable impl of the original trait
/// for the original type. On the internal copies they would duplicate the symbol, so each engine
/// strips them there.
#[cfg(feature = "unroll_traits")]
pub(crate) fn is_symbol_attr(a: &Attribute) -> bool {
    let p = a.path();
    p.is_ident("no_mangle") || p.is_ident("export_name") || p.is_ident("link_section")
}

/// The symbol-defining attributes among `attrs` (see [`is_symbol_attr`]).
#[cfg(feature = "unroll_traits")]
pub(crate) fn symbol_attrs(attrs: &[Attribute]) -> Vec<Attribute> {
    attrs
        .iter()
        .filter(|a| is_symbol_attr(a))
        .cloned()
        .collect()
}

#[cfg(feature = "unroll_traits")]
fn get_random() -> u64 {
    identity_to_u64(&get_crate_identity())
}

#[cfg(feature = "unroll_traits")]
fn get_crate_identity() -> String {
    "decycle".to_string()
}

/// `prefix` plus [`name_suffix`] of `seed`: how both engines name what they generate.
pub(crate) fn suffixed_ident(prefix: &str, seed: u64) -> proc_macro2::Ident {
    proc_macro2::Ident::new(
        &format!("{prefix}{}", name_suffix(seed)),
        proc_macro2::Span::call_site(),
    )
}

/// The fresh binding for a destructured, `mut` or `ref` parameter at position `ix`. Both engines
/// turn such a parameter into a plain ident so the forwarding call can pass it on. The ident must
/// not collide with a user parameter.
pub(crate) fn arg_ident(ix: usize, seed: u64) -> proc_macro2::Ident {
    suffixed_ident(&format!("__decycle_arg{ix}_"), seed)
}

/// The suffix of every generated identifier, in both engines. Only the seed differs. The ranked
/// engine seeds from the crate identity, because its parts come from separate macro expansions
/// that must agree on names. The structural engine seeds from the module's tokens, so its names
/// also differ per module.
///
/// The seed is hashed with [`identity_to_u64`] (FNV-1a), not `DefaultHasher`: std does not keep
/// that stable across releases, so generated names, and diagnostics that show them, could change
/// with the toolchain.
pub(crate) fn name_suffix(seed: u64) -> String {
    format!("{seed:016x}")
}

fn identity_to_u64(value: &str) -> u64 {
    // Deterministic FNV-1a hash for stable crate-local randomness.
    const FNV_OFFSET: u64 = 0xcbf29ce484222325;
    const FNV_PRIME: u64 = 0x100000001b3;
    let mut hash = FNV_OFFSET;
    for byte in value.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV_PRIME);
    }
    hash
}
