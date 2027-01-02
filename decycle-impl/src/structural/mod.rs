//! The structural engine (`#[decycle(structural)]`). It breaks a trait-obligation cycle by giving
//! each cycle member a `#[repr(transparent)]` terminator `__XxxTerm`. The terminator carries the
//! trait impl, and the natural type's impl layout-casts to it. It emits no runtime machinery.
//!
//! Only impls of traits marked `#[decycle]` in the module take part, as in the ranked engine.
//!
//! A method bound that mentions `Self` (`fn apply<F: Fn(&Self)>`) is rejected. The method is
//! emitted twice, once per `Self`, and one caller-supplied `F` cannot satisfy both. The error
//! points at `fn(&Self)` or `&dyn Fn(&Self)`, which the layout cast can carry.

use proc_macro2::{Span, TokenStream};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use syn::{
    parse_quote, spanned::Spanned, Attribute, GenericArgument, Ident, ImplItem, Item, ItemEnum,
    ItemImpl, ItemMod, ItemStruct, Path, PathArguments, ReturnType, Type, WherePredicate,
};
use template_quote::{quote, ToTokens};

mod analyze;
mod codegen;
mod collect;
mod member_bindings;
mod rho;
#[cfg(test)]
mod tests;

use crate::names::bare_ident;

pub(crate) use analyze::*;
pub(crate) use codegen::*;
pub(crate) use collect::*;
pub(crate) use rho::*;

/// Apply `#[decycle(structural)]` to `module`, for macro authors. `decycle` is the path to the
/// decycle crate; its first segment is used to recognise `#[<crate>::decycle]` on inner items.
pub fn process_module(module: ItemMod, decycle: &Path) -> TokenStream {
    expand_or_fall_back(module, decycle, None)
}

/// `process_module` for `#[decycle(structural, module = path)]`.
///
/// `module_path` must be absolute (`crate::..`, `$crate::..` or `::..`), have no generic
/// arguments, and end in the module's name; otherwise this aborts. The cycle is solved on the
/// module as written. Then each re-emitted item has its bare or `self::` names of module types
/// and traits spelled `<module_path>::X`, so an `#[announce]` on it sees only absolute paths. A
/// check that `module_path` names this module is emitted into it.
pub fn process_module_at(module: ItemMod, module_path: &Path, decycle: &Path) -> TokenStream {
    let scope = crate::module_path::ModuleScope::new(module_path, &module);
    expand_or_fall_back(module, decycle, Some(&scope))
}

/// [`process_module`], with the cycle taken from `graph` instead of from the module's spelling.
///
/// The module is rewritten from `graph` first, as `crate::ranked::process_module_with_graph` does,
/// with the same limits: the impl of each `in_module = true` node (found by its whole header) gets
/// its trait spelled bare, and its self type too when it is written `self::X` (node types in their
/// arguments too), and its where clause replaced by the node's where clause and one bound for each
/// node the impl's node has an edge to: an `in_module = false` node's bound as the graph holds it
/// (its `for<..>` binder too), or an `in_module = true` node's self type and trait as written. In
/// each bound the trait and every node type written `self::X` are spelled bare, wherever the node
/// type is (`[Box<Value<S>>; 2]`). A `Self` in a bound or in the trait's arguments is written as
/// the self type, its left-out lifetimes named in the header first (`Sub<'_>` is
/// `Sub<'__decycle_self_0>`). A node type is spelled bare only when it is written bare or
/// `self::X`; any other path (`crate::ast::Expr`, also in `mod ast`, or `crate::other::Leaf`) is
/// left as written, and its impl is emitted as written. Such an impl on a cycle of the graph is a
/// compile error at its self type, which says to spell the module's own types bare or `self::X`.
/// A node's trait, and the trait of each bound written, must be routed by its last segment and be
/// that trait: spelled bare or `self::Tr`, or routed by a `#[decycle] use` of the same path, or by
/// a `#[decycle] use` under another name, such as a trampoline announced with `macro_name`
/// (`#[decycle] use path::to::__tramp_Tr as Tr;`), which is taken for any trait named `Tr` unless
/// the module declares a trait `Tr` itself, or a `use` without `#[decycle]` binds `Tr` to another
/// path (a compile error). A path to the module's own trait through the crate (`crate::ast::Tr` in
/// `mod ast`) is not taken for it. An impl of the module for a type that is not a path (`(X, Y)`,
/// `&'x X`) of a node's trait gets that trait spelled bare too. An `in_module = true` node whose
/// header no impl has, and a node written as a bound that does not parse as a where predicate, are
/// compile errors. `analyze_items` makes an edge to an `in_module = true` node only for a bound
/// spelled as its self type and trait; a hand-built graph should too. The impl's own where clause
/// is not read. A bound on a type parameter that spells a node's trait by path is copied as
/// written, and the engine reads it as an opt-out; spell such a bound bare. A bound on a projection
/// that names no node type (`<Alias as Proj>::Y: Tr`) is no cycle bound to the engine, even when a
/// custom `peel` puts it in the graph, and the cycle fails with `E0275`. A compile error of the
/// rewrite comes with the module as given, its `#[decycle]` markers taken, and only the premises
/// in the where clauses of the nodes' impls, so the cycle does not overflow on top.
pub fn process_module_with_graph(
    module: ItemMod,
    graph: &crate::analysis::Graph,
    decycle: &Path,
) -> TokenStream {
    match crate::analysis::rebuild(module, graph, decycle) {
        Ok(module) => process_module(module, decycle),
        Err(out) => out,
    }
}

fn expand_or_fall_back(
    module: ItemMod,
    decycle: &Path,
    scope: Option<&crate::module_path::ModuleScope>,
) -> TokenStream {
    match expand(module.clone(), decycle, scope) {
        Ok(ts) => ts,
        Err(e) => {
            // Re-emit the module with the error, so later code still sees its items.
            let err = e.to_compile_error();
            let module = as_written(quiet(module, decycle, scope), scope);
            quote! { #err #module }
        }
    }
}

/// `module` for the fallback after an error, as the ranked engine emits it: its markers taken, and
/// without the global bounds of its `#[decycle]` traits on its own types
/// (`crate::ranked::opt_out::quiet`). Left on, a marker is an unknown attribute, and rustc
/// overflows on each cyclic bound. The markers are taken without their checks, so the error stays
/// alone (a marker with arguments is reported once the error is fixed).
fn quiet(
    mut module: ItemMod,
    decycle: &Path,
    scope: Option<&crate::module_path::ModuleScope>,
) -> ItemMod {
    let decycle_crate = decycle.segments.first().map(|seg| seg.ident.clone());
    if let Some((_, items)) = &mut module.content {
        let routed = crate::markers::take_marked_unchecked(items, decycle_crate.as_ref());
        let own_types = crate::ranked::opt_out::ModuleTypes::of(items, &routed, scope);
        for item in items.iter_mut() {
            *item = crate::ranked::opt_out::quiet(item.clone(), &routed, &own_types);
        }
    }
    module
}

/// `module` as written. Under `module = path` it is also qualified and gets the path check.
fn as_written(mut module: ItemMod, scope: Option<&crate::module_path::ModuleScope>) -> TokenStream {
    if let Some(scope) = scope {
        scope.qualify_module(&mut module);
        if let Some((_, items)) = &mut module.content {
            items.push(Item::Verbatim(scope.path_check()));
        }
    }
    module.to_token_stream()
}

/// `scope` is the attribute's `module = path`, if any. The cycle is solved on the module as
/// written; re-emitted items are qualified only on output.
fn expand(
    mut module: ItemMod,
    decycle: &Path,
    scope: Option<&crate::module_path::ModuleScope>,
) -> syn::Result<TokenStream> {
    let qualify = |item: &Item| match scope {
        Some(scope) => scope.qualify_item(item),
        None => item.clone(),
    };
    let decycle_crate = decycle
        .segments
        .first()
        .map(|s| s.ident.clone())
        .ok_or_else(|| syn::Error::new(decycle.span(), "empty decycle path"))?;

    // Reject value-level generic growth first. No engine can break it, and left alone it shows up
    // as a monomorphisation limit that names generated internals.
    crate::growth::check_value_generic_growth(&module, decycle)?;

    // Hash the module before any change, so the nonce is stable.
    let nonce = make_nonce(&module.to_token_stream());

    let brace_items = match &mut module.content {
        Some((_, items)) => items,
        None => {
            return Err(syn::Error::new(
                module.span(),
                "#[decycle(structural)] must be applied to an inline module with a body",
            ))
        }
    };

    // A `#[decycle]` in a nested module is rejected, as in the ranked engine.
    let decycle_traits = collect_decycle_traits(brace_items, &decycle_crate);
    if brace_items.iter().any(|item| matches!(item, Item::Mod(_))) {
        // If that aborts, emit the module with its markers taken and nested modules as written,
        // not the caller's fallback.
        proc_macro_error::set_dummy(as_written(module.clone(), scope));
        for item in module.content.iter().flat_map(|(_, items)| items) {
            if let Item::Mod(nested) = item {
                crate::markers::check_submodule(nested, &decycle_crate);
            }
        }
    }
    let brace_items = &mut module
        .content
        .as_mut()
        .expect("an inline module, checked above")
        .1;

    let mut items = brace_items.clone();

    // Nothing to unroll is a silent no-op, not an error (unlike the ranked engine). The markers
    // are already stripped, and the impls are valid Rust on their own.
    if decycle_traits.is_empty() {
        return Ok(as_written(module, scope));
    }

    let mut model = Model::collect(&items, nonce)?;
    let sccs = model.cyclic_sccs(&decycle_traits);
    if sccs.is_empty() {
        return Ok(as_written(module, scope));
    }
    // Like every error here, this one gets the quiet fallback (`expand_or_fall_back`).
    check_supertraits_on_cycle(&model, &sccs, &decycle_traits)?;

    // The impls of one cycle share their non-cyclic premises. A terminator impl reaches the other
    // members through their natural impls, which need their own leaf premises. Plain Rust proves
    // those through the cyclic bound, but the unroll strips that bound, so the member must state
    // them itself. This does not change what a natural impl requires in effect: the stripped bound
    // already required them. Impls outside the cycle get nothing.
    if share_cycle_premises(brace_items, &sccs, &model) {
        items = brace_items.clone();
        model = Model::collect(&items, nonce)?;
    }

    let mut replaced_impls: HashSet<(String, String)> = HashSet::new();
    // Ordered, so terminators are emitted in a stable order.
    let mut cycle_adts: BTreeSet<String> = BTreeSet::new();
    for scc in &sccs {
        for (ty, tr) in &scc.pairs {
            replaced_impls.insert((ty.clone(), tr.clone()));
            cycle_adts.insert(ty.clone());
        }
    }

    let mut out = TokenStream::new();

    // The layout-cast helper. `a` goes into `ManuallyDrop` and is never moved again, so the
    // `transmute_copy` result is its only owner. Moving `a` after the copy (e.g. into `forget`)
    // would retag any `Box` or `&mut` inside it and invalidate the copy: Stacked-Borrows UB.
    // Reading through a shared `&ManuallyDrop<A>` does no retag.
    // `transmute_copy` does not check sizes, so `#guard::<A, B>::OK` asserts them after
    // monomorphization. A size mismatch is then a compile error. It is an associated const
    // because inline `const {}` needs Rust 1.79, above the MSRV.
    let cast = cast_ident(nonce);
    let guard = sizeguard_ident(nonce);
    out.extend(quote! {
        #[allow(dead_code)]
        struct #guard<__A, __B>(::core::marker::PhantomData<(fn() -> __A, fn() -> __B)>);
        #[allow(dead_code)]
        impl<__A, __B> #guard<__A, __B> {
            const OK: () = ::core::assert!(
                ::core::mem::size_of::<__A>() == ::core::mem::size_of::<__B>(),
                "decycle internal error: layout cast between differently-sized types",
            );
        }
        #[inline]
        #[allow(dead_code)]
        unsafe fn #cast<__A, __B>(a: __A) -> __B {
            let () = #guard::<__A, __B>::OK;
            let a = ::core::mem::ManuallyDrop::new(a);
            ::core::mem::transmute_copy::<::core::mem::ManuallyDrop<__A>, __B>(&a)
        }
    });

    // Re-emit every item except the replaced impls. The terminator is `#[repr(transparent)]`, so
    // the natural types need no repr change.
    for it in &items {
        if let Item::Impl(im) = it {
            if let (Some(key), Some(self_id)) = (impl_trait_key(im), impl_self_ident(im)) {
                if replaced_impls.contains(&(self_id.to_string(), key)) {
                    continue;
                }
            }
        }
        out.extend(qualify(it).to_token_stream());
    }

    // One terminator per cycle member, even if it is cyclic under several traits.
    for m in &cycle_adts {
        let adt = model
            .adts
            .get(m)
            .ok_or_else(|| syn::Error::new(Span::call_site(), format!("unknown ADT {m}")))?;
        out.extend(make_term_item(adt, model.nonce));
    }

    for scc in &sccs {
        out.extend(codegen_scc(&model, scc)?);
    }

    if let Some(scope) = scope {
        out.extend(scope.path_check());
    }

    let attrs = &module.attrs;
    let vis = &module.vis;
    let unsafety = &module.unsafety;
    let mod_token = &module.mod_token;
    let ident = &module.ident;
    Ok(quote! {
        #(#attrs)*
        #vis #unsafety #mod_token #ident {
            #out
        }
    })
}

/// Reject a cycle pair `(T, Sub)` whose trait `Sub`, declared in the module, has a `#[decycle]`
/// supertrait `Sup` that the module implements for `T`, but not on a cycle. The terminator of `T`
/// implements only the pairs on a cycle, so its impl of `Sub` would fail with `E0277`
/// (`__TTerm: Sup`). A supertrait implemented only outside the module is left to rustc: a blanket
/// impl there may cover the terminator.
fn check_supertraits_on_cycle(
    model: &Model,
    sccs: &[Scc],
    routed: &HashSet<String>,
) -> syn::Result<()> {
    let on_cycle = |ty: &str, tr: &str| sccs.iter().any(|scc| scc.contains(ty, tr));
    let mut errors: Option<syn::Error> = None;
    for im in &model.impls {
        let (ty, sub) = (im.self_ident.to_string(), &im.trait_key);
        let Some(decl) = model.traits.get(sub).filter(|_| on_cycle(&ty, sub)) else {
            continue;
        };
        // `trait Sub: Sup` or `trait Sub where Self: Sup`.
        let on_self = crate::names::type_predicates(&decl.generics)
            .filter(|pt| matches!(&pt.bounded_ty, Type::Path(tp) if tp.path.is_ident("Self")))
            .flat_map(|pt| &pt.bounds);
        for bound in decl.supertraits.iter().chain(on_self) {
            let syn::TypeParamBound::Trait(tb) = bound else {
                continue;
            };
            let Some(sup) = trait_key(&tb.path).filter(|k| routed.contains(k)) else {
                continue;
            };
            let implemented = model
                .impls
                .iter()
                .any(|other| other.trait_key == sup && other.self_ident == im.self_ident);
            if !implemented || on_cycle(&ty, &sup) {
                continue;
            }
            let e = syn::Error::new_spanned(
                &im.item.self_ty,
                format!(
                    "#[decycle(structural)]: `{ty}: {sub}` is on a cycle, but `{ty}: {sup}` is not, \
                     and `{sup}` is a supertrait of `{sub}`. This engine implements `{sub}` for a \
                     stand-in type of `{ty}` that implements only the traits `{ty}` has on a \
                     cycle, so the stand-in lacks `{sup}` (rustc would report E0277 on it). Use \
                     the ranked engine (`#[decycle]` without `structural`), which accepts this, or \
                     put `{ty}: {sup}` on the cycle too."
                ),
            );
            match &mut errors {
                Some(all) => all.combine(e),
                None => errors = Some(e),
            }
        }
    }
    errors.map_or(Ok(()), Err)
}

/// Give each cycle's impls the premises of the impls their cyclic bounds reach, in place.
/// Returns whether any impl changed.
///
/// A premise is a predicate with no bound that is an edge of the same cycle. Two passes of
/// `crate::premise_flow` run per cycle:
///
/// - Along the bounds, across traits: an impl gets the premises of every impl its cyclic bounds
///   reach, with parameters mapped through the bound. `Term: Size<T>` reaching
///   `impl<U> Size<U> for Term where U: Clone` gives `T: Clone`. A premise with no mapping is
///   skipped. A bound on a wrapper reaches a member only if the wrapper's impl needs it (see
///   `cycle_edges`).
/// - By name, per trait: an impl takes the premises of the impls of its trait that its bounds
///   reach, which in a cycle are all of them unless a wrapper cuts the way. A predicate goes only
///   into an impl that declares all its parameters. A `Self`-mentioning one is never shared. This
///   covers bounds the first pass cannot match.
///
/// Cycles share no impl, so each is handled on its own.
fn share_cycle_premises(items: &mut [Item], sccs: &[Scc], model: &Model) -> bool {
    let adt_names: HashSet<String> = model.adts.keys().cloned().collect();
    let in_scc = |im: &ItemImpl, scc: &Scc| {
        impl_trait_key(im)
            .zip(impl_self_ident(im))
            .is_some_and(|(key, ty)| scc.contains(&ty.to_string(), &key))
    };
    let mut changed = false;
    for scc in sccs {
        // The impls as written. A wrapper's impl may be outside the cycle.
        let (edges, reach) = {
            let module_impls: Vec<&ItemImpl> = items
                .iter()
                .filter_map(|item| match item {
                    Item::Impl(im) => Some(im),
                    _ => None,
                })
                .collect();
            let written: Vec<&ItemImpl> = module_impls
                .iter()
                .copied()
                .filter(|im| in_scc(im, scc))
                .collect();
            let edges: Vec<Vec<crate::premise_flow::CycleEdge>> = written
                .iter()
                .map(|im| cycle_edges(im, &written, &module_impls, scc, &adt_names))
                .collect();
            let reach = reached_impls(&written, &edges);
            (edges, reach)
        };
        let mut impls: Vec<&mut ItemImpl> = items
            .iter_mut()
            .filter_map(|item| match item {
                Item::Impl(im) if in_scc(im, scc) => Some(im),
                _ => None,
            })
            .collect();
        let mut traits: Vec<&String> = scc.pairs.iter().map(|(_, tr)| tr).collect();
        traits.sort();
        traits.dedup();
        let by_name: Vec<(Vec<usize>, Vec<Vec<usize>>)> = traits
            .into_iter()
            .filter_map(|trait_name| {
                let members: Vec<usize> = (0..impls.len())
                    .filter(|k| impl_trait_key(impls[*k]).as_deref() == Some(trait_name.as_str()))
                    .collect();
                // The siblings each one reaches.
                let sources = members
                    .iter()
                    .map(|i| {
                        (0..members.len())
                            .filter(|j| members[*j] != *i && reach[*i].contains(&members[*j]))
                            .collect()
                    })
                    .collect();
                (members.len() >= 2).then_some((members, sources))
            })
            .collect();
        let is_edge =
            |im: &ItemImpl, pred: &WherePredicate| is_cycle_edge(im, pred, scc, &adt_names);
        changed |= crate::premise_flow::share_premises(
            &mut impls,
            &edges,
            &is_edge,
            crate::premise_flow::Respell::Any,
            &by_name,
        );
    }
    changed
}

/// The bounds of `im` that are edges of `scc`, one per member a bound reaches. Each comes with the
/// cycle impls (`impls`) that may discharge it.
///
/// A bound on a type that wraps members reaches them through the wrapper's impl. If the module
/// implements the wrapper (`module_impls`), only what that impl demands is followed
/// (`premise_flow::wrapper_demands`): `Tag<Term>: Size<T>` reaches `Term` through
/// `impl<T, X: Size<T>> Size<T> for Tag<X>`, and nothing through `impl<T, X> Size<T> for Tag<X>`.
/// Otherwise the wrapper is taken to need every member inside it (`Box<Term<S>>: Size<T>` is the
/// edge to `Term<S>`).
fn cycle_edges(
    im: &ItemImpl,
    impls: &[&ItemImpl],
    module_impls: &[&ItemImpl],
    scc: &Scc,
    adt_names: &HashSet<String>,
) -> Vec<crate::premise_flow::CycleEdge> {
    let cx = EdgeCx {
        im,
        impls,
        module_impls,
        scc,
        adt_names,
    };
    let mut out = Vec::new();
    for pt in crate::names::type_predicates(&im.generics) {
        let mut pt = pt.clone();
        pt.bounded_ty = subst_self(&pt.bounded_ty, &im.self_ty);
        cx.edges_of(&pt, 0, &mut out);
    }
    out
}

/// How many wrappers deep `cycle_edges` follows what a wrapper's impl demands. Past that, a
/// wrapper is taken to need every member inside it.
const WRAPPER_DEPTH: usize = 8;

/// What `cycle_edges` reads a bound against.
struct EdgeCx<'a> {
    im: &'a ItemImpl,
    impls: &'a [&'a ItemImpl],
    module_impls: &'a [&'a ItemImpl],
    scc: &'a Scc,
    adt_names: &'a HashSet<String>,
}

impl EdgeCx<'_> {
    /// The edges of predicate `pt` of `self.im`, `Self` resolved.
    fn edges_of(
        &self,
        pt: &syn::PredicateType,
        depth: usize,
        out: &mut Vec<crate::premise_flow::CycleEdge>,
    ) {
        let members = local_ref_paths(&pt.bounded_ty, self.adt_names);
        let head = crate::names::local_type_head_ident(crate::names::strip_parens(&pt.bounded_ty));
        for bound in &pt.bounds {
            let syn::TypeParamBound::Trait(tb) = bound else {
                continue;
            };
            let Some(key) = trait_key(&tb.path) else {
                continue;
            };
            let is_member = |name: &Ident| self.scc.contains(&name.to_string(), &key);
            let cyclic: Vec<&syn::TypePath> = members
                .iter()
                .filter(|m| bare_ident(&m.path).is_some_and(is_member))
                .collect();
            if cyclic.is_empty() {
                continue;
            }
            if !head.as_ref().is_some_and(is_member) && depth < WRAPPER_DEPTH {
                let demands =
                    crate::premise_flow::wrapper_demands(self.im, pt, tb, self.module_impls);
                if let Some(demands) = demands {
                    for q in &demands {
                        self.edges_of(q, depth + 1, out);
                    }
                    continue;
                }
            }
            for member in cyclic {
                out.push(crate::premise_flow::CycleEdge::new(
                    Type::Path(member.clone()),
                    pt,
                    tb,
                    self.impls,
                ));
            }
        }
    }
}

/// The impls each impl of a cycle reaches along `edges`, through one bound or more. An impl sets
/// out along the edges of every impl of its `(type, trait)` pair, as the cycle's graph does. So in
/// a cycle every impl reaches every other, unless a wrapper the module implements cuts the way.
fn reached_impls(
    impls: &[&ItemImpl],
    edges: &[Vec<crate::premise_flow::CycleEdge>],
) -> Vec<HashSet<usize>> {
    let pair = |k: usize| (impl_self_ident(impls[k]), impl_trait_key(impls[k]));
    let step = |k: usize| -> Vec<usize> {
        (0..impls.len())
            .filter(|s| pair(*s) == pair(k))
            .flat_map(|s| edges[s].iter().flat_map(|e| e.candidates.iter().copied()))
            .collect()
    };
    (0..impls.len())
        .map(|i| {
            let mut seen = HashSet::new();
            let mut todo = step(i);
            while let Some(j) = todo.pop() {
                if seen.insert(j) {
                    todo.extend(step(j));
                }
            }
            seen
        })
        .collect()
}

/// Does `pred` carry a bound that is an edge of `scc`? `reduce_generics` strips these.
fn is_cycle_edge(
    im: &ItemImpl,
    pred: &WherePredicate,
    scc: &Scc,
    adt_names: &HashSet<String>,
) -> bool {
    let WherePredicate::Type(pt) = pred else {
        return false;
    };
    let refs = local_refs(&subst_self(&pt.bounded_ty, &im.self_ty), adt_names);
    pt.bounds.iter().any(|b| {
        matches!(b, syn::TypeParamBound::Trait(tb) if trait_key(&tb.path)
            .is_some_and(|key| refs.iter().any(|r| scc.contains(r, &key))))
    })
}

/// Collect the traits marked `#[decycle]` (on a `trait` or a `use`) and strip the markers.
fn collect_decycle_traits(items: &mut [Item], decycle_crate: &Ident) -> HashSet<String> {
    let mut traits = HashSet::new();
    for marked in crate::markers::take_marked(items, decycle_crate) {
        match marked {
            crate::markers::Marked::Trait(t) => {
                traits.insert(t.ident.to_string());
            }
            crate::markers::Marked::Use(u, names) => {
                traits.extend(names.iter().map(|i| i.to_string()));
                // This engine only needs the trait's name. The import itself may go unused.
                u.attrs.push(parse_quote!(#[allow(unused_imports)]));
            }
        }
    }
    traits
}
