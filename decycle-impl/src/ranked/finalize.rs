use crate::generics_fmt::{masked, param_decl, split_lifetimes, type_const_idents, DeclBounds};
use crate::helper::*;
use crate::names::{trait_fns, type_has};
use crate::unify::Subst;
use proc_macro2::{Span, TokenStream};
use proc_macro_error::*;
use std::collections::{HashMap, HashSet};
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::*;
use template_quote::quote;

macro_rules! parse_quote {
    ($($tt:tt)*) => {
        syn::parse2(::template_quote::quote!($($tt)*)).unwrap()
    };
}

macro_rules! name {
    ($($arg:tt)*) => {
        name(&format!($($arg)*))
    };
}

fn name(s: &str) -> Ident {
    crate::suffixed_ident(s, crate::get_random())
}

// Declared after the macros above, so that their textual scope covers it.
#[path = "wrapper.rs"]
pub(crate) mod wrapper;

#[path = "coverage.rs"]
mod coverage;

/// The `#[decycle]` traits of the module by ident: each trait, the position of its rank parameter,
/// and the impls of it the module takes over.
type Table = HashMap<Ident, (ItemTrait, usize, Vec<ItemImpl>)>;

/// Rewrites a bare path to a table trait into its ranked twin, e.g. `Evaluate` →
/// `ranked_traits::EvaluateRanked<Rank, ()>`.
///
/// An inductive impl applies it twice: with `(Rank,)` on the trait path only, then with
/// `Rank` on the whole impl.
struct TraitReplacer {
    /// Trait ident → (rank_loc, ranked path such as `ranked_traits::EvaluateRanked`).
    table: HashMap<Ident, (usize, Path)>,
    rank_type: Type,
    /// Set by `keep_premise_calls`.
    premises: Option<Premises>,
    /// The qualified paths that reach the public trait where the visitor is (`Routes`), by
    /// `route_key`. Empty outside the impl's items.
    routes: HashSet<String>,
}

/// What `TraitReplacer` needs to tell a qualified path on a premise from one on an edge: the heads
/// of the impls taken over, and every type parameter declared in the impl.
struct Premises {
    heads: HashSet<Ident>,
    params: HashSet<Ident>,
    /// By trait: the items a body reaches through the public trait on a member (`public_items`).
    public: HashMap<Ident, HashSet<Ident>>,
    /// By trait: its methods.
    methods: HashMap<Ident, HashSet<Ident>>,
    /// Where qualified paths reach the public trait (`Routes`).
    routes: Routes,
}

/// Which qualified paths of an impl reach the public trait, by `route_key`: the member and the
/// trait of each qualified call of a method that names an associated type (`public_items`), on a
/// cycle member named by its head. Not on `Self`, nor on a member whose impl of the trait has a
/// bare-param cyclic bound (`impl<T: Tr> Tr for Wrap<T>`): the public impl of such a type needs the
/// real `T: Tr`, which the ranked copy does not have.
///
/// Every qualified path on the same member and trait then goes there too, so that the types around
/// such a call are the ones it returns: in a body, those of that body (`let r: Result<u32, <Stmt as
/// Tr<A>>::Error> = <Stmt as Tr<A>>::run(..)`); in an associated type or a signature, those of any
/// body (`type Error = <Stmt as Tr<A>>::Error;` for a body that returns the call's result). A
/// qualified path on a member and trait that no qualified call names this way stays ranked, so it
/// agrees with a method call's result (`let r: .. <Stmt as Tr<A>>::Error = s.run(..)`).
#[derive(Default)]
struct Routes {
    /// By method: the keys its body routes.
    by_body: HashMap<Ident, HashSet<String>>,
    /// The keys any body routes.
    any: HashSet<String>,
}

/// The key of the qualified path on `ty` to the trait `trait_ident` in `Routes`.
fn route_key(ty: &Type, trait_ident: &Ident) -> String {
    format!("{}|{}", quote!(#ty), trait_ident)
}

/// The trait segment and the item segment of a qualified path, with `self::` skipped:
/// `<Stmt as self::Tr<A>>::run` gives `Tr<A>` and `run`.
fn qself_trait_and_item<'p>(
    qs: &QSelf,
    path: &'p Path,
) -> Option<(&'p PathSegment, &'p PathSegment)> {
    if path.leading_colon.is_some() {
        return None;
    }
    let offset = if qs.position > 1 {
        self_offset(path)
    } else {
        0
    };
    if qs.position <= offset || qs.position >= path.segments.len() {
        return None;
    }
    Some((&path.segments[offset], &path.segments[qs.position]))
}

/// Whether `item` is a method of `trait_ident` (not an associated type).
fn trait_fns_named(premises: &Premises, trait_ident: &Ident, item: &Ident) -> bool {
    premises
        .methods
        .get(trait_ident)
        .is_some_and(|m| m.contains(item))
}

/// The items of `trait_` that a body reaches through the public trait when it names them on a
/// cycle member by a qualified path: each associated type, and each method whose signature names
/// one (`fn run(a: &A) -> Result<Self, Self::Error>`).
///
/// Through the ranked twin, such an associated type is opaque in a body. The member's bound is
/// rank-lowered to `Stmt<S>: TrRanked<Rank, A>`, and at a generic `Rank` rustc cannot normalize
/// `<Stmt<S> as TrRanked<Rank, A>>::Error`: it knows only the trait's bounds on it. Through the
/// public trait it is the member's own type, as when the body names the trait by its path
/// (`<Stmt<S> as crate::Tr<A>>::run`). The public impl enters the rank chain from the top, so the
/// call needs nothing the impl does not state already: its premises reach the callee's along the
/// bound. A method whose signature names no associated type stays on the ranked twin.
fn public_items(trait_: &ItemTrait) -> HashSet<Ident> {
    let assoc: HashSet<Ident> = trait_
        .items
        .iter()
        .filter_map(|item| match item {
            TraitItem::Type(t) => Some(t.ident.clone()),
            _ => None,
        })
        .collect();
    struct Names<'a> {
        assoc: &'a HashSet<Ident>,
        found: bool,
    }
    impl<'ast> syn::visit::Visit<'ast> for Names<'_> {
        fn visit_type_path(&mut self, tp: &'ast TypePath) {
            let is_self = |ty: &Type| {
                matches!(
                    crate::names::strip_parens(ty),
                    Type::Path(p) if p.qself.is_none() && p.path.is_ident("Self")
                )
            };
            // `Self::Error`, or `<Self as Tr>::Error`.
            let item = match &tp.qself {
                None if tp.path.leading_colon.is_none()
                    && tp.path.segments.len() > 1
                    && tp.path.segments[0].ident == "Self" =>
                {
                    tp.path.segments.get(1)
                }
                Some(q) if is_self(&q.ty) => tp.path.segments.get(q.position),
                _ => None,
            };
            self.found |= item.is_some_and(|seg| self.assoc.contains(&seg.ident));
            syn::visit::visit_type_path(self, tp);
        }
    }
    let names_assoc = |sig: &Signature| {
        let mut v = Names {
            assoc: &assoc,
            found: false,
        };
        syn::visit::Visit::visit_signature(&mut v, sig);
        v.found
    };
    trait_fns(trait_)
        .filter(|tf| names_assoc(&tf.sig))
        .map(|tf| tf.sig.ident.clone())
        .chain(assoc.iter().cloned())
        .collect()
}

impl TraitReplacer {
    /// The replacer to each trait of `table`'s ranked twin, spelled `#prefix TraitRanked`.
    fn new(table: &Table, prefix: &TokenStream, rank_type: Type) -> Self {
        let table = table
            .iter()
            .map(|(ident, (_, rank_loc, _))| {
                let ranked = parse_quote!(#prefix #{name!("{}Ranked", ident)});
                (ident.clone(), (*rank_loc, ranked))
            })
            .collect();
        Self {
            table,
            rank_type,
            premises: None,
            routes: HashSet::new(),
        }
    }

    /// For the inductive copy of `impl_`, inside `shadowing_module`: leave a qualified path whose
    /// self type is a premise (`<Leaf as Tr<A>>::run`) on the original trait, spelled `super::Tr`,
    /// as `requalify_foreign_premises` leaves the premise `Leaf: Tr<A>`. The self type is read by
    /// `ranked_target`, the test that tells the bounds apart. Its ranked twin has no impl for a
    /// type outside the cycle (E0277).
    ///
    /// A qualified call on a cycle member of a method whose signature names an associated type
    /// (`public_items`) is left on the original trait too, with the paths around it (`Routes`):
    /// `<Stmt<S> as Tr<A>>::run(a, d)?` then sees `Stmt`'s own `Error`. The member must be named by
    /// its head. A type parameter has only its rank-lowered bound in the impl, and a wrapper no head
    /// names may have no public impl that the impl can prove.
    ///
    /// A type parameter of any item inside `impl_` counts as the impl's, so a method's `T` in
    /// `<T as Tr>::run` stays ranked, as its bound `T: Tr` is.
    fn keep_premise_calls(mut self, impl_: &ItemImpl, table: &Table) -> Self {
        struct Params(HashSet<Ident>);
        impl<'ast> syn::visit::Visit<'ast> for Params {
            fn visit_type_param(&mut self, tp: &'ast TypeParam) {
                self.0.insert(tp.ident.clone());
                syn::visit::visit_type_param(self, tp);
            }
        }
        let mut params = Params(HashSet::new());
        syn::visit::Visit::visit_item_impl(&mut params, impl_);
        let mut premises = Premises {
            heads: cycle_self_heads(table),
            params: params.0,
            public: table
                .iter()
                .map(|(ident, (trait_, _, _))| (ident.clone(), public_items(trait_)))
                .collect(),
            methods: table
                .iter()
                .map(|(ident, (trait_, _, _))| {
                    (
                        ident.clone(),
                        trait_fns(trait_).map(|f| f.sig.ident.clone()).collect(),
                    )
                })
                .collect(),
            routes: Routes::default(),
        };
        // The heads of the members whose impl of a trait has a bare-param cyclic bound.
        let bare: HashSet<String> = table
            .iter()
            .flat_map(|(trait_ident, (_, _, impls))| {
                impls
                    .iter()
                    .filter(|im| impl_has_bare_param_cyclic_bound(im, table))
                    .filter_map(move |im| {
                        type_head_ident(&im.self_ty).map(|h| format!("{h}|{trait_ident}"))
                    })
            })
            .collect();
        struct Calls<'a> {
            premises: &'a Premises,
            bare: &'a HashSet<String>,
            found: HashSet<String>,
        }
        impl<'ast> syn::visit::Visit<'ast> for Calls<'_> {
            fn visit_expr_path(&mut self, ep: &'ast ExprPath) {
                if let Some(qs) = &ep.qself {
                    if let Some((trait_seg, item)) = qself_trait_and_item(qs, &ep.path) {
                        let p = self.premises;
                        let names_assoc = p
                            .public
                            .get(&trait_seg.ident)
                            .is_some_and(|items| items.contains(&item.ident))
                            && trait_fns_named(p, &trait_seg.ident, &item.ident);
                        let member = ranked_target(&qs.ty, &p.heads, &p.params)
                            == Some(Target::Member)
                            && !type_head_ident(&qs.ty).is_some_and(|h| {
                                self.bare.contains(&format!("{h}|{}", trait_seg.ident))
                            });
                        if names_assoc && member {
                            self.found.insert(route_key(&qs.ty, &trait_seg.ident));
                        }
                    }
                }
                syn::visit::visit_expr_path(self, ep);
            }
        }
        let mut routes = Routes::default();
        for item in &impl_.items {
            if let ImplItem::Fn(f) = item {
                let mut calls = Calls {
                    premises: &premises,
                    bare: &bare,
                    found: HashSet::new(),
                };
                syn::visit::Visit::visit_block(&mut calls, &f.block);
                routes.any.extend(calls.found.iter().cloned());
                routes.by_body.insert(f.sig.ident.clone(), calls.found);
            }
        }
        premises.routes = routes;
        self.premises = Some(premises);
        self
    }

    /// Whether the qualified path `<ty as trait_ident<..>>::item`, where the visitor is, reaches
    /// the public trait (see `keep_premise_calls` and `Routes`).
    fn reaches_public(&self, ty: &Type, trait_ident: &Ident, item: Option<&PathSegment>) -> bool {
        let (Some(premises), Some(item)) = (self.premises.as_ref(), item) else {
            return false;
        };
        premises
            .public
            .get(trait_ident)
            .is_some_and(|items| items.contains(&item.ident))
            && self.routes.contains(&route_key(ty, trait_ident))
    }

    /// Visit `node` with the routes `keys` (see `Routes`).
    fn with_routes(&mut self, keys: Option<HashSet<String>>, visit: impl FnOnce(&mut Self)) {
        let outer = std::mem::replace(&mut self.routes, keys.unwrap_or_default());
        visit(self);
        self.routes = outer;
    }

    /// Whether `ty`, the self type of a qualified path, is a premise target (see
    /// `keep_premise_calls`). A type that syntax cannot place is not: `_`, a projection (`T::Out`,
    /// `<T as X>::Y`, `Self::Out`), `dyn ..` or `impl ..`. It stays on the ranked twin, as before.
    fn is_premise_target(&self, ty: &Type) -> bool {
        let Some(premises) = &self.premises else {
            return false;
        };
        struct Placeable<'a> {
            premises: &'a Premises,
            ok: bool,
        }
        impl<'ast> syn::visit::Visit<'ast> for Placeable<'_> {
            fn visit_type(&mut self, ty: &'ast Type) {
                match ty {
                    Type::Infer(_)
                    | Type::ImplTrait(_)
                    | Type::TraitObject(_)
                    | Type::Macro(_)
                    | Type::Verbatim(_)
                    | Type::Path(TypePath { qself: Some(_), .. }) => self.ok = false,
                    _ => syn::visit::visit_type(self, ty),
                }
            }
            fn visit_path(&mut self, path: &'ast Path) {
                // `Self::Out`, `T::Out`, `B::Out`: a projection.
                let projection = path.leading_colon.is_none()
                    && path.segments.len() > 1
                    && path.segments.first().is_some_and(|first| {
                        first.ident == "Self"
                            || self.premises.params.contains(&first.ident)
                            || self.premises.heads.contains(&first.ident)
                    });
                if projection {
                    self.ok = false;
                }
                syn::visit::visit_path(self, path);
            }
            fn visit_expr(&mut self, _: &'ast Expr) {
                // An array length says nothing about the type.
            }
        }
        let mut v = Placeable { premises, ok: true };
        syn::visit::Visit::visit_type(&mut v, ty);
        v.ok && ranked_target(ty, &premises.heads, &premises.params).is_none()
    }

    /// The ranked path for the written trait segment `seg` (`Trait<A>` →
    /// `ranked_traits::TraitRanked<Rank, A>`), when its trait is in the table.
    fn ranked(&self, seg: &PathSegment) -> Option<Path> {
        let (rank_loc, replacement) = self.table.get(&seg.ident)?;
        let mut new_path = replacement.clone();
        new_path.segments.last_mut().unwrap().arguments = seg.arguments.clone();
        path_insert_type_arg(&mut new_path, *rank_loc, self.rank_type.clone());
        Some(new_path)
    }

    /// Rewrites `Trait` or `Trait::method` (optionally after a no-op `self::`) when `Trait`
    /// is in the table. Returns whether it did; on a miss `path` is unchanged.
    fn try_replace_path(&self, path: &mut Path) -> bool {
        // `::Trait` is a path to the item itself, the opt-out: left as written.
        if path.leading_colon.is_some() {
            return false;
        }
        let offset = self_offset(path);
        let rest_len = path.segments.len() - offset;
        if rest_len != 1 && rest_len != 2 {
            return false;
        }
        let Some(mut new_path) = self.ranked(&path.segments[offset]) else {
            return false;
        };
        // `Trait::method` -> `ranked_traits::TraitRanked<Rank, ...>::method`
        new_path
            .segments
            .extend(path.segments.iter().skip(offset + 1).cloned());
        *path = new_path;
        true
    }

    /// The same for qualified paths such as `<_ as Trait>::method` or `<T as Trait>::Assoc`,
    /// where the trait is the first segment (optionally after `self`).
    ///
    /// With `keep_premise_calls`, a path whose self type is a premise target, or that a body
    /// reaches through the public trait (`reaches_public`), is respelled
    /// `<Leaf as super::Trait>::method` instead. It returns `false` then, so the caller still
    /// visits the self type and the arguments.
    fn try_replace_qself_path(&self, qself: &mut Option<QSelf>, path: &mut Path) -> bool {
        // `<_ as ::Trait>::method` names the item itself, the opt-out: left as written.
        let Some(qs) = qself.as_mut().filter(|_| path.leading_colon.is_none()) else {
            return false;
        };
        // A leading `self` can only be part of the "as Trait" portion when there's a
        // segment after it still within that portion (qs.position > 1).
        let offset = if qs.position > 1 {
            self_offset(path)
        } else {
            0
        };
        // In `<_ as Trait>::method`, qself.position is 1 and path is `Trait::method`.
        if qs.position <= offset || qs.position > path.segments.len() {
            return false;
        }
        let Some(mut new_path) = self.ranked(&path.segments[offset]) else {
            return false;
        };
        let trait_seg = &path.segments[offset];
        if self.is_premise_target(&qs.ty)
            || self.reaches_public(&qs.ty, &trait_seg.ident, path.segments.get(qs.position))
        {
            // `<Leaf as self::Tr>::run` -> `<Leaf as super::Tr>::run`: the public trait, seen
            // from `shadowing_module`.
            let span = path.segments[offset].ident.span();
            let rest: Vec<PathSegment> = path.segments.iter().skip(offset).cloned().collect();
            path.segments = std::iter::once(PathSegment::from(Ident::new("super", span)))
                .chain(rest)
                .collect();
            qs.position = qs.position - offset + 1;
            return false;
        }
        // Shift the QSelf position for the dropped `self::` and the longer replacement.
        qs.position = qs.position - offset - 1 + new_path.segments.len();
        new_path
            .segments
            .extend(path.segments.iter().skip(offset + 1).cloned());
        path.segments = new_path.segments;
        true
    }
}

/// `1` when `path` starts with a no-op, argument-less `self` segment followed by at least
/// one more segment (`self::Trait`, `self::Trait::method`), else `0`.
fn self_offset(path: &Path) -> usize {
    if path.leading_colon.is_none()
        && path.segments.len() > 1
        && path.segments[0].ident == "self"
        && matches!(path.segments[0].arguments, PathArguments::None)
    {
        1
    } else {
        0
    }
}

impl syn::visit_mut::VisitMut for TraitReplacer {
    fn visit_path_mut(&mut self, path: &mut Path) {
        if !self.try_replace_path(path) {
            syn::visit_mut::visit_path_mut(self, path);
        }
    }

    fn visit_expr_path_mut(&mut self, expr_path: &mut ExprPath) {
        if !self.try_replace_qself_path(&mut expr_path.qself, &mut expr_path.path) {
            syn::visit_mut::visit_expr_path_mut(self, expr_path);
        }
    }

    fn visit_type_path_mut(&mut self, type_path: &mut TypePath) {
        if !self.try_replace_qself_path(&mut type_path.qself, &mut type_path.path) {
            syn::visit_mut::visit_type_path_mut(self, type_path);
        }
    }

    /// Visits the body with the routes of that body, and the signature with those of any body: a
    /// signature that names a routed associated type must agree with the impl's definition of it.
    fn visit_impl_item_fn_mut(&mut self, f: &mut ImplItemFn) {
        for attr in &mut f.attrs {
            self.visit_attribute_mut(attr);
        }
        self.visit_visibility_mut(&mut f.vis);
        let routes = self.premises.as_ref().map(|p| &p.routes);
        let (any, body) = (
            routes.map(|r| r.any.clone()),
            routes.and_then(|r| r.by_body.get(&f.sig.ident).cloned()),
        );
        self.with_routes(any, |this| this.visit_signature_mut(&mut f.sig));
        self.with_routes(body, |this| this.visit_block_mut(&mut f.block));
    }

    /// An associated type's definition sees the routes of any body (see `Routes`).
    fn visit_impl_item_type_mut(&mut self, t: &mut ImplItemType) {
        let any = self.premises.as_ref().map(|p| p.routes.any.clone());
        self.with_routes(any, |this| {
            syn::visit_mut::visit_impl_item_type_mut(this, t)
        });
    }

    /// Leaves an input-position `impl Trait` untouched. It becomes a method generic that
    /// must stay bounded by the public trait: the argument comes from outside the cycle.
    /// A ranked bound here would disagree with the ranked trait's own (E0276/E0277).
    fn visit_type_impl_trait_mut(&mut self, _: &mut syn::TypeImplTrait) {}
}

/// Strips the cyclic bounds from `generics` and returns the rest unchanged. The caller adds
/// them back rank-lowered.
///
/// A bound is cyclic when either holds:
///
/// 1. its trait is spelled bare (`Tr`, `self::Tr`) and names a `#[decycle]` trait, and its target
///    is one the ranked chain descends (`ranked_target`): a cycle self type named bare, `Self`, a
///    bare type parameter, or a wrapper that names a member bare;
/// 2. its trait path is depth-fragile (`super::`/`self::`-rooted) and its last segment names a
///    `#[decycle]` trait. These impls are re-emitted in deeper modules, where such a prefix
///    names a different item.
///
/// So a leaf bound such as `Integer: Spanned<Span = X>` survives: its target has no ranked impl.
/// A `crate::`-rooted or absolute path is never cyclic, for the trait or for the target
/// (`crate::p1::B: Tr` beside `use crate::p1::B;`); that is the opt-out.
///
/// With `keep_bareparam`, a cyclic bound on a bare type parameter (`impl<T: Cb>`) is kept. The
/// final delegating impl keeps the user's real `T: Cb` this way. The extra premise never blocks
/// `Wrap<T>: CaRanked<InitialRank>`.
fn remove_cyclic_bounds(
    generics: &Generics,
    replacing_table: &Table,
    keep_bareparam: bool,
) -> Generics {
    let param_idents = crate::names::type_param_idents(generics);
    let self_heads = cycle_self_heads(replacing_table);
    let mut g = generics.clone();
    retain_trait_bounds(&mut g, |ty, trait_path| {
        let mut probe = trait_path.clone();
        crate::names::strip_leading_self(&mut probe);
        let last_names_cyclic = probe
            .segments
            .last()
            .is_some_and(|seg| replacing_table.contains_key(&seg.ident));
        let names_cyclic_trait =
            last_names_cyclic && crate::helper::path_is_depth_fragile(trait_path);
        let bare_names_cyclic = crate::names::bare_ident(trait_path)
            .is_some_and(|ident| replacing_table.contains_key(ident));
        // Targets the ranked chain can descend (`ranked_target`): a cycle self type, `Self`, a
        // bare impl param, or a wrapper peel kept whole (`(B, crate::other::Leaf)`). A bare param
        // counts even though it is often a leaf premise. From the impls alone,
        // `impl<T: Cb> Ca for Wrap<T>` (a real edge through `T`) and a leaf `T: Parse<A>` look the
        // same; telling them apart needs the field graph, which decycle never reads.
        let target = ranked_target(ty, &self_heads, &param_idents);
        let is_bareparam_target = target == Some(Target::Param);
        let target_is_participant = target.is_some();
        // A crate-rooted or absolute path is never cyclic. That opt-out is the only way a leaf
        // premise on a bare type parameter survives.
        let is_cyclic_bound = names_cyclic_trait || (bare_names_cyclic && target_is_participant);
        let is_bareparam = keep_bareparam && is_bareparam_target;
        !is_cyclic_bound || is_bareparam
    });
    g
}

/// Whether `path` is one segment, with no leading `::`, that names a trait of `table` (`Tr`,
/// `Tr<A>`): the bare spelling of a cyclic trait.
fn names_table_trait(path: &Path, table: &Table) -> bool {
    path.leading_colon.is_none()
        && path.segments.len() == 1
        && table.contains_key(&path.segments[0].ident)
}

/// Respells a bare table trait `path` as `super::Tr`: the public trait as seen from inside
/// `shadowing_module`, which binds the bare name to an empty dummy. Returns whether it did.
fn qualify_super(path: &mut Path, table: &Table) -> bool {
    if !names_table_trait(path, table) {
        return false;
    }
    let seg = path.segments[0].clone();
    *path = parse_quote!(super::#seg);
    true
}

/// The head idents of every type that implements a cyclic trait in this module: the targets a
/// rank-lowered bound can descend into.
fn cycle_self_heads(replacing_table: &Table) -> HashSet<Ident> {
    replacing_table
        .values()
        .flat_map(|(_, _, impls)| impls.iter())
        .filter_map(|im| crate::helper::type_head_ident(&im.self_ty))
        .collect()
}

/// Keeps a foreign-target premise on the original trait inside `shadowing_module`.
///
/// `remove_cyclic_bounds` keeps a where-predicate that names a table trait bare but whose target
/// is no cycle participant (`Vec<crate::other::Stmt>: Tr`). It is a leaf premise, not an edge.
/// Inside `shadowing_module`, `TraitReplacer` would rank-lower it to `TrRanked<Rank>`, which a
/// foreign head cannot prove. A bare `Tr` there would also resolve to the module's empty dummy.
/// So this respells the bare trait as `super::Tr`, which `TraitReplacer` leaves alone.
///
/// Used on the inductive copy and the register-once fn, which live inside `shadowing_module`.
/// The leaf and final impls already resolve the bare spelling to the public trait.
///
/// It is narrow on purpose:
/// - Only where-clause predicates. An inline bound (`impl<T: Tr>`) always targets a participant.
/// - A participant target (the `remove_cyclic_bounds` test) is skipped: it is an edge the rank
///   rewrite must lower.
/// - Only a predicate with a bare table-trait bound is rewritten. `remove_cyclic_bounds` strips
///   the `self::`/`super::` spellings anyway.
/// - The whole predicate is respelled, target included (e.g. a `dyn Tr` inside it).
fn requalify_foreign_premises(generics: &mut Generics, replacing_table: &Table) {
    let param_idents = crate::names::type_param_idents(generics);
    let self_heads = cycle_self_heads(replacing_table);
    let Some(wc) = &mut generics.where_clause else {
        return;
    };

    struct Requalify<'a> {
        table: &'a Table,
    }
    impl syn::visit_mut::VisitMut for Requalify<'_> {
        fn visit_path_mut(&mut self, path: &mut Path) {
            if !qualify_super(path, self.table) {
                syn::visit_mut::visit_path_mut(self, path);
            }
        }
    }

    let is_bare_routed = |b: &TypeParamBound| matches!(b, TypeParamBound::Trait(tb) if names_table_trait(&tb.path, replacing_table));
    for pred in wc.predicates.iter_mut() {
        let WherePredicate::Type(pt) = pred else {
            continue;
        };
        let target_is_participant =
            ranked_target(&pt.bounded_ty, &self_heads, &param_idents).is_some();
        if target_is_participant || !pt.bounds.iter().any(is_bare_routed) {
            continue;
        }
        syn::visit_mut::VisitMut::visit_where_predicate_mut(
            &mut Requalify {
                table: replacing_table,
            },
            pred,
        );
    }
}

/// Replaces every bare `Self` type (not `Self::Assoc`) with `self_ty` in the param bounds and
/// where-clause. A kept side bound such as `where Self: Debug` needs this when it is copied
/// onto a free fn, which has no `Self` (E0411).
fn subst_bare_self_in_generics(generics: &Generics, self_ty: &Type) -> Generics {
    let mut g = generics.clone();
    syn::visit_mut::VisitMut::visit_generics_mut(&mut SelfSubst::bare(self_ty), &mut g);
    g
}

/// The same for one type: every bare `Self` in `ty` (`Vec<Self>`, `(Self, u8)`) becomes `self_ty`.
fn subst_bare_self_in_type(ty: &Type, self_ty: &Type) -> Type {
    let mut t = ty.clone();
    syn::visit_mut::VisitMut::visit_type_mut(&mut SelfSubst::bare(self_ty), &mut t);
    t
}

/// What the methods of a leaf impl (`impl XxxRanked<rank> for T`) do.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LeafBody {
    /// The floor with `support_infinite_cycle`: re-enter the original impl at full height through
    /// the fn pointer the registry holds.
    Reentry,
    /// The floor without it: `unimplemented!("decycle: cycle limit reached")`.
    Limit,
    /// The twin of a floor at `decoy_rank`, which no call resolves to: `unreachable!`.
    Decoy,
}

fn emit_impl_items_leaf(
    impl_: &ItemImpl,
    trait_: &ItemTrait,
    body: LeafBody,
    decycle: &Path,
) -> TokenStream {
    let mut output = TokenStream::new();
    let trait_ident = &trait_.ident;
    let self_targs = impl_trait_args(impl_);

    for item in impl_.items.iter() {
        match item {
            ImplItem::Fn(ImplItemFn {
                attrs,
                defaultness,
                sig,
                ..
            }) => {
                // Reject `#[cfg]` on a trait-member method: its ranked copies must stay in step
                // with the original under rustc's cfg pass, which the per-method rewrite cannot
                // guarantee. An extra (non-member) cfg'd method rides along in the inductive
                // impl copy, so skip it here.
                if !crate::extract_cfg_attrs(attrs).is_empty() {
                    let is_member = trait_fns(trait_).any(|tf| tf.sig.ident == sig.ident);
                    if is_member {
                        abort!(
                            &sig.ident,
                            "decycle: `#[cfg]`/`#[cfg_attr]` on trait method `{}` inside a #[decycle] cycle is not supported", &sig.ident;
                            help = "gate the whole `impl` or type with the `#[cfg]` instead of the individual method"
                        );
                    }
                    continue;
                }
                let mut sig = sig.clone();
                // Keep `Self`: it must resolve to the leaf impl's self type to match the ranked
                // trait. Only desugar `impl Trait`.
                desugar_impl_trait_inputs(&mut sig);

                for (param_ix, input) in sig.inputs.iter_mut().enumerate() {
                    input.reduce_pat(param_ix);
                }

                let tokens = match body {
                    LeafBody::Limit => {
                        quote!(::core::unimplemented!("decycle: cycle limit reached"))
                    }
                    LeafBody::Decoy => {
                        quote!(::core::unreachable!(
                            "decycle: the decoy rank is never selected"
                        ))
                    }
                    LeafBody::Reentry => {
                        // `variable()` gives the bare ident, without `mut` or subpatterns, which
                        // are not valid call arguments.
                        let fn_call_args: Vec<TokenStream> =
                            sig.inputs.iter().map(|p| p.variable()).collect();
                        let margs = type_const_idents(&sig.generics);
                        let mk = name!("__Mk_{}_{}", trait_ident, &sig.ident);
                        let fa = name!("__Fp_{}_{}", trait_ident, &sig.ident);

                        // The alias declares only the params its fn-pointer type uses (E0091), so
                        // recompute the same mask here. It is positional, so impl-side renames do
                        // not matter. Marker keys stay unfiltered.
                        let (s_used, tmask, mmask) = {
                            let tf = trait_fns(trait_)
                                .find(|tf| tf.sig.ident == sig.ident)
                                .unwrap_or_else(|| {
                                    abort!(
                                        &sig.ident,
                                        "method `{}` not found on #[decycle] trait `{}`",
                                        &sig.ident,
                                        trait_ident
                                    )
                                });
                            let s_ident = name!("DclSelf");
                            let s_ty: Type = parse_quote!(#s_ident);
                            let trait_path_full = original_trait_path(trait_);
                            let norm = normalize_reentry_sig(tf, &s_ty, &trait_path_full);
                            reentry_used_mask(trait_, &norm, &s_ident)
                        };
                        let inst: Vec<TokenStream> = s_used
                            .then(|| quote!(Self))
                            .into_iter()
                            .chain(masked(&self_targs, &tmask).map(|a| quote!(#a)))
                            .chain(masked(&margs, &mmask).map(|i| quote!(#i)))
                            .collect();

                        let fp = fingerprint_expr(
                            decycle,
                            &quote!(Self),
                            impl_self_may_be_unsized(impl_),
                            &trait_.generics,
                            &self_targs,
                            Some(&sig.generics),
                        );

                        // The transmute names both types, never `_`. The source is `*const ()`:
                        // the registry hands out the fn pointer with its provenance. A `usize`
                        // would strip it and make this call UB.
                        quote! {
                            let __dcl_f = unsafe {
                                ::core::mem::transmute::<
                                    *const (),
                                    #fa #(if !inst.is_empty()) { <#(#inst),*> }
                                >(#decycle::__reentry::lookup::<
                                    #mk<Self #(for a in &self_targs) {, #a} #(for i in &margs) {, #i}>
                                >(#fp))
                            };
                            // Without `unsafe`, a `{ ... }` here would trip `unused_braces`.
                            #(if sig.unsafety.is_some()) { unsafe { __dcl_f(#(#fn_call_args),*) } }
                            #(else) { __dcl_f(#(#fn_call_args),*) }
                        }
                    }
                };
                output.extend(quote!(#defaultness #sig { #tokens }));
            }
            o => output.extend(quote!(#o)),
        }
    }
    output
}

/// `impl_`'s method `sig` as `trait_` declares it, in the impl's terms, for the final delegating
/// impl. The trait's parameters become the impl's trait arguments, and a parameter of the method
/// that would clash with a name of the impl is renamed.
///
/// The delegating impl's associated types are its ranked twin's (`type Out = <Self as
/// MkRanked<..>>::Out`), which it proves by a `where` clause. When that clause names a parameter,
/// rustc reads `Self::Out` through it and cannot normalize it to what the impl wrote. So the impl's
/// own signature (`-> Result<Self, i64>`) would not match the trait's (`-> Result<Self, Self::Out>`,
/// E0053), while the trait's own does.
///
/// The trait's signature is pasted into the impl's scope, so a name must not change meaning there.
/// A lifetime a `for<..>` binds in it is renamed apart from the impl's lifetimes and those of its
/// trait arguments (else `for<'a>` shadows the impl's `'a`, E0496, or captures an `'a` a trait
/// argument brings in).
///
/// `None` when the trait's signature cannot be said in the impl's terms; the impl's own signature
/// is used then. That is so for a `'_` trait argument or one with an elided lifetime, a projection
/// through a parameter the impl fixes, a name of the trait's signature that the impl declares as a
/// parameter (the trait's `Q` is an item, the impl's a parameter), and a trait argument with a
/// lifetime in an input of a method with no `&self` and an elided lifetime in its output (the
/// output's lifetime would no longer be the one input lifetime, E0106).
fn trait_declared_signature(
    trait_: &ItemTrait,
    impl_: &ItemImpl,
    sig: &Signature,
) -> Option<Signature> {
    use crate::unify::{Apply, Names, Params, Reading, Value};
    use syn::visit::Visit;
    use syn::visit_mut::VisitMut;
    let mut decl = trait_fns(trait_)
        .find(|tf| tf.sig.ident == sig.ident)?
        .sig
        .clone();
    let args: Vec<GenericArgument> = match &impl_.trait_.as_ref()?.1.segments.last()?.arguments {
        PathArguments::None => Vec::new(),
        PathArguments::AngleBracketed(ab) => ab.args.iter().cloned().collect(),
        PathArguments::Parenthesized(_) => return None,
    };

    // An elided lifetime in a trait argument is the impl's own. Pasted into the method it would be
    // a new one of the method's.
    if args.iter().any(has_elided_lifetime) {
        return None;
    }

    // Rename the method's own parameters apart from every name the impl brings in.
    let mut taken = Names::default();
    for arg in &args {
        taken.visit_generic_argument(arg);
    }
    let mut written = Names::default();
    written.visit_signature(&decl);
    let impl_params = Params::of(impl_);
    let trait_params = Params::of_generics(&trait_.generics);
    let in_use = |name: &str| {
        taken.idents.contains(name)
            || taken.lifetimes.contains(name)
            || impl_params.names.contains(name)
            || impl_params.lifetimes.contains(name)
            || trait_params.names.contains(name)
            || trait_params.lifetimes.contains(name)
    };
    // In the case each kind's lint asks for: `TDcl`, `N_DCL`, `'a_dcl`.
    let mut fresh_names: HashSet<String> = HashSet::new();
    let mut fresh = |name: &str, suffix: &str| {
        let mut n = 0;
        loop {
            let candidate = format!(
                "{name}{suffix}{}",
                if n == 0 { String::new() } else { n.to_string() }
            );
            if !in_use(&candidate)
                && !written.idents.contains(&candidate)
                && !written.lifetimes.contains(&candidate)
                && fresh_names.insert(candidate.clone())
            {
                return candidate;
            }
            n += 1;
        }
    };
    let (mut method, mut renamed) = (Params::none(), Params::none());
    let mut rename = crate::unify::Subst::new();
    for p in decl.generics.params.iter_mut() {
        match p {
            GenericParam::Type(tp) if in_use(&tp.ident.to_string()) => {
                let to = Ident::new(&fresh(&tp.ident.to_string(), "Dcl"), tp.ident.span());
                method.names.insert(tp.ident.to_string());
                renamed.names.insert(to.to_string());
                rename.insert(tp.ident.to_string(), Value::Type(parse_quote!(#to)));
                tp.ident = to;
            }
            GenericParam::Const(cp) if in_use(&cp.ident.to_string()) => {
                let to = Ident::new(&fresh(&cp.ident.to_string(), "_DCL"), cp.ident.span());
                method.names.insert(cp.ident.to_string());
                method.consts.insert(cp.ident.to_string());
                renamed.names.insert(to.to_string());
                renamed.consts.insert(to.to_string());
                rename.insert(cp.ident.to_string(), Value::Const(parse_quote!(#to)));
                cp.ident = to;
            }
            GenericParam::Lifetime(lp) if in_use(&lp.lifetime.to_string()) => {
                let name = fresh(&lp.lifetime.to_string(), "_dcl");
                method.lifetimes.insert(lp.lifetime.to_string());
                rename.insert(
                    lp.lifetime.to_string(),
                    Value::Lifetime(Lifetime::new(&name, lp.lifetime.span())),
                );
            }
            _ => {}
        }
    }
    // A lifetime a `for<..>` binds. The trait's signature cannot use its name for anything else (a
    // binder may not shadow a lifetime in scope, E0496), so renaming every use of it is sound.
    let binder_renames: HashMap<String, Lifetime> = written
        .bound
        .iter()
        .filter(|b| in_use(b))
        .map(|b| {
            let to = fresh(b, "_dcl");
            (b.clone(), Lifetime::new(&to, Span::call_site()))
        })
        .collect();
    crate::premise_flow::RenameLifetimes(&binder_renames).visit_signature_mut(&mut decl);
    let mut apply = Apply::new(&rename, &method, &renamed, Reading::Premises);
    apply.visit_signature_mut(&mut decl);
    if apply.failed {
        return None;
    }
    // A name the trait's signature uses that the impl declares as a parameter means that
    // parameter in the impl (`Q` an item in the trait's scope, the impl's `impl<Q>`). The trait's
    // own parameters are substituted below, so they do not count.
    let mut heads = PathHeads::default();
    heads.visit_signature(&decl);
    if heads.0.iter().any(|h| {
        impl_params.names.contains(h)
            && !trait_params.names.contains(h)
            && !renamed.names.contains(h)
    }) {
        return None;
    }

    // The trait's parameters, as the impl's trait arguments.
    let (mut lifetimes, mut rest) = (Vec::new(), Vec::new());
    for arg in args {
        match arg {
            GenericArgument::Lifetime(l) if l.ident != "_" => lifetimes.push(l),
            GenericArgument::Type(_) | GenericArgument::Const(_) => rest.push(arg),
            _ => return None,
        }
    }
    let (mut lifetimes, mut rest) = (lifetimes.into_iter(), rest.into_iter());
    let mut subst = crate::unify::Subst::new();
    for p in &trait_.generics.params {
        let (name, value) = match p {
            GenericParam::Lifetime(lp) => {
                (lp.lifetime.to_string(), Value::Lifetime(lifetimes.next()?))
            }
            GenericParam::Type(tp) => match rest.next()? {
                GenericArgument::Type(ty) => (tp.ident.to_string(), Value::Type(ty)),
                _ => return None,
            },
            GenericParam::Const(cp) => match rest.next()? {
                GenericArgument::Const(e) => (cp.ident.to_string(), Value::Const(e)),
                GenericArgument::Type(Type::Path(tp)) if tp.qself.is_none() => (
                    cp.ident.to_string(),
                    Value::Const(Expr::Path(ExprPath {
                        attrs: Vec::new(),
                        qself: None,
                        path: tp.path,
                    })),
                ),
                _ => return None,
            },
        };
        subst.insert(name, value);
    }
    if lifetimes.next().is_some() || rest.next().is_some() {
        return None;
    }
    // Without `&self`, an elided output lifetime is the one input lifetime. A trait argument that
    // brings a lifetime into an input makes it two (E0106).
    let self_ref =
        matches!(decl.receiver(), Some(r) if r.reference.is_some() && r.colon_token.is_none());
    if !self_ref && output_elides_a_lifetime(&decl.output) {
        let mut inputs = Names::default();
        for input in &decl.inputs {
            inputs.visit_fn_arg(input);
        }
        let brings_lifetime = |v: &Value| match v {
            Value::Lifetime(_) => true,
            Value::Type(t) => {
                let names = Names::of_value(v);
                !names.lifetimes.is_empty() || type_has(t, &|t| matches!(t, Type::Reference(_)))
            }
            Value::Const(_) => false,
        };
        if subst.iter().any(|(name, v)| {
            (inputs.idents.contains(name) || inputs.lifetimes.contains(name)) && brings_lifetime(v)
        }) {
            return None;
        }
    }
    let mut apply = Apply::new(&subst, &trait_params, &impl_params, Reading::Premises);
    apply.visit_signature_mut(&mut decl);
    (!apply.failed).then_some(decl)
}

/// The first segment of each relative path a node names: what the path resolves through.
#[derive(Default)]
struct PathHeads(HashSet<String>);

impl syn::visit::Visit<'_> for PathHeads {
    fn visit_path(&mut self, p: &Path) {
        if p.leading_colon.is_none() {
            if let Some(first) = p.segments.first() {
                self.0.insert(first.ident.to_string());
            }
        }
        syn::visit::visit_path(self, p);
    }
}

/// Whether `arg` has an elided lifetime: a `&` without one, or `'_`.
fn has_elided_lifetime(arg: &GenericArgument) -> bool {
    #[derive(Default)]
    struct Elided(bool);
    impl syn::visit::Visit<'_> for Elided {
        fn visit_type_reference(&mut self, r: &TypeReference) {
            self.0 |= r.lifetime.is_none();
            syn::visit::visit_type_reference(self, r);
        }
        fn visit_lifetime(&mut self, l: &Lifetime) {
            self.0 |= l.ident == "_";
        }
    }
    let mut e = Elided::default();
    syn::visit::Visit::visit_generic_argument(&mut e, arg);
    e.0
}

/// Whether the return type elides a lifetime (`&u8`, `Ref<'_>`).
fn output_elides_a_lifetime(output: &ReturnType) -> bool {
    match output {
        ReturnType::Default => false,
        ReturnType::Type(_, ty) => has_elided_lifetime(&GenericArgument::Type((**ty).clone())),
    }
}

fn emit_impl_items_delegate(
    impl_: &ItemImpl,
    trait_: &ItemTrait,
    path: TokenStream,
    // `Some` for the final delegating impl of a bare-param impl, or of an impl whose ranked
    // frames cannot register their own `Self: T` (rule 1): prepend those registrations to each
    // method body, with those of the bare-param bounds (`entry_param_registrations`).
    bareparam: Option<(&ItemTrait, &Path, TokenStream)>,
) -> TokenStream {
    let mut output = TokenStream::new();
    for item in &impl_.items {
        match item {
            ImplItem::Fn(ImplItemFn {
                attrs,
                sig,
                defaultness,
                ..
            }) => {
                // Skip a cfg-gated method. It rides along in the inductive impl copy; delegating it
                // would name a missing ranked method.
                if !crate::extract_cfg_attrs(attrs).is_empty() {
                    continue;
                }
                let mut sig =
                    trait_declared_signature(trait_, impl_, sig).unwrap_or_else(|| sig.clone());
                for (ix, input) in sig.inputs.iter_mut().enumerate() {
                    input.reduce_pat(ix);
                }
                // Turbofish the method's type/const generics so a param used only in a bound
                // stays inferable. Not with `impl Trait` inputs: E0632 forbids explicit args.
                let margs = type_const_idents(&sig.generics);
                let do_turbofish = !margs.is_empty() && !sig_has_impl_trait_input(&sig);
                // This body calls into the rank chain, so its registrations must stay live for
                // the whole descent. That is why the scope opens here, not in
                // `build_self_registrations`. The scope also bounds the undo log: a `register`
                // outside any scope would log a record nothing reclaims. Priming survives,
                // because closing a scope rolls back only displaced keys, not new ones.
                let prologue = match &bareparam {
                    Some((trait_, decycle, below)) => {
                        // The impl's own `Self: T` re-entry registrations. Rule 1 skips them
                        // for a bare-param impl, because the rank-rewritten inductive frame
                        // cannot prove `Wrap<T>: Ca`, and for an impl that does not state a side
                        // bound its chain needs. Here, outside `shadowing_module`, `Self: Ca` is
                        // assumed (and a bare-param impl's real `T: Cb` is in scope). With
                        // `T = Concrete`, the key `Mk_Ca<Wrap<Concrete>>` equals the floor's
                        // lookup key, so the floor and every later re-entry are covered. The
                        // fingerprint matches the floor's by construction.
                        let rt = quote!(#{name!("shadowing_module")}::#{name!("ranked_traits")});
                        let regs = build_self_registrations(trait_, impl_, &sig, &rt, decycle);
                        let scope_guard = name!("__dcl_reentry_scope");
                        quote! {
                            let #scope_guard = #decycle::__reentry::scope();
                            #regs
                            #below
                        }
                    }
                    None => TokenStream::new(),
                };
                // Copy `#[track_caller]`, lint and hint attrs here so caller location and
                // method lint controls still apply. Symbol attrs (`#[no_mangle]`) go only here:
                // this is the one callable copy, on the original type and trait.
                let prop = crate::propagated_method_attrs(attrs);
                let sym = crate::symbol_attrs(attrs);
                output.extend(quote! {
                    #(for a in &prop) { #a }
                    #(for a in &sym) { #a }
                    #defaultness #sig {
                        #prologue
                        #path::#{&sig.ident}
                        #(if do_turbofish) { ::<#(#margs),*> }
                        (
                            #(for input in &sig.inputs), {
                                #{input.variable()}
                            }
                        )
                    }
                })
            }
            ImplItem::Type(ImplItemType {
                ident, generics, ..
            }) => {
                // Pass a GAT's own params (`type Assoc<'a, T>;`) on the right side too.
                let targs = generics.ty_generics();
                output.extend(quote! {
                    type #ident #generics = #path::#ident #targs;
                })
            }
            ImplItem::Const(ImplItemConst { ident, ty, .. }) => output.extend(quote! {
                const #ident: #ty = #path::#ident;
            }),
            other => abort!(other, "unsupported item in an impl of a #[decycle] trait"),
        }
    }
    output
}

/// Every bare `Self` in `sig` replaced by `base_self_ty`, except in the receiver, which keeps its
/// `Self` (`self: Box<Self>`).
fn replace_self(sig: &mut Signature, base_self_ty: &Type) {
    let mut replacer = SelfSubst {
        skip_receivers: true,
        ..SelfSubst::bare(base_self_ty)
    };
    syn::visit_mut::VisitMut::visit_signature_mut(&mut replacer, sig);
}

/// Desugars each input-position `impl Trait` into a fresh method type parameter
/// (`ImplTrait{N}`) with the same bounds.
///
/// A bound naming a `#[decycle]` trait stays on the public trait and is never rank-lowered. The
/// argument comes from outside the cycle, and one value cannot satisfy `TRanked<Rank>` at every
/// rank. The ranked trait keeps the public bound too. So `TraitReplacer` skips `impl Trait`, and
/// the inductive impl desugars only after the ranking passes.
fn desugar_impl_trait_inputs(sig: &mut Signature) {
    let mut param_counter = 0usize;
    for input in &mut sig.inputs {
        let FnArg::Typed(PatType { ty, .. }) = input else {
            continue;
        };
        let Type::ImplTrait(impl_trait) = &**ty else {
            continue;
        };
        let param_name = name!("ImplTrait{}", param_counter);
        param_counter += 1;
        let bounds = impl_trait.bounds.clone();
        sig.generics.params.push(GenericParam::Type(TypeParam {
            colon_token: (!bounds.is_empty()).then(Default::default),
            bounds,
            ..TypeParam::from(param_name.clone())
        }));
        **ty = parse_quote!(#param_name);
    }
}

/// In input-position `impl Trait` bounds only, respells a bare `#[decycle]` trait as
/// `super::Tr`. Inside `shadowing_module` the bare name means an empty dummy, so this reaches
/// the public trait instead. Only the inductive impls live in `shadowing_module`. The ranked
/// trait, leaf impls and re-entry fn live in `ranked_traits`, where the bare name already means
/// the public trait. Both spellings must name the same trait, or the method bounds disagree
/// (E0276).
fn qualify_apit_cyclic_bounds_super(sig: &mut Signature, replacing_table: &Table) {
    use syn::visit_mut::VisitMut;

    struct Qualifier<'a> {
        table: &'a Table,
    }

    impl VisitMut for Qualifier<'_> {
        fn visit_type_impl_trait_mut(&mut self, it: &mut syn::TypeImplTrait) {
            for bound in it.bounds.iter_mut() {
                if let syn::TypeParamBound::Trait(tb) = bound {
                    qualify_super(&mut tb.path, self.table);
                }
            }
            // No recursion: a cyclic trait inside generic args (`impl Foo<Bar>`) is not a bound.
        }
    }

    Qualifier {
        table: replacing_table,
    }
    .visit_signature_mut(sig);
}

fn process_trait_item_for_ranked(item: &TraitItem) -> TraitItem {
    let mut item = item.clone();
    if let TraitItem::Fn(TraitItemFn { sig, .. }) = &mut item {
        // Keep any default body: an impl of the ranked trait that omits a defaulted method
        // must fall back to it (else E0046).
        desugar_impl_trait_inputs(sig);
    }
    item
}

/// Replaces `Self` with a concrete type in a type tree. With a `trait_path`, also a `Self::Assoc`
/// projection, which becomes `<S as Trait<...>>::Assoc` (a bare `S::Assoc` would not resolve on a
/// generic `S`); without one, it substitutes only a bare `Self` (`Self`, `Vec<Self>`).
struct SelfSubst<'a> {
    s_ty: &'a Type,
    trait_path: Option<&'a Path>,
    /// Leave a receiver's type (`self: Box<Self>`) as written.
    skip_receivers: bool,
}

impl<'a> SelfSubst<'a> {
    fn new(s_ty: &'a Type, trait_path: &'a Path) -> Self {
        SelfSubst {
            trait_path: Some(trait_path),
            ..SelfSubst::bare(s_ty)
        }
    }

    fn bare(s_ty: &'a Type) -> Self {
        SelfSubst {
            s_ty,
            trait_path: None,
            skip_receivers: false,
        }
    }
}

impl syn::visit_mut::VisitMut for SelfSubst<'_> {
    fn visit_receiver_mut(&mut self, receiver: &mut Receiver) {
        if !self.skip_receivers {
            syn::visit_mut::visit_receiver_mut(self, receiver);
        }
    }

    fn visit_type_mut(&mut self, ty: &mut Type) {
        if let Type::Path(TypePath { qself: None, path }) = ty {
            if path.is_ident("Self") {
                *ty = self.s_ty.clone();
                return;
            }
            if let Some(trait_path) = self.trait_path.filter(|_| {
                path.leading_colon.is_none()
                    && path.segments.len() > 1
                    && path.segments[0].ident == "Self"
            }) {
                let rest = path.segments.iter().skip(1);
                *ty = parse_quote!(<#{self.s_ty} as #trait_path> #(for seg in rest) { :: #seg });
                return;
            }
        }
        syn::visit_mut::visit_type_mut(self, ty);
    }
}

/// Gives every elided lifetime in `ty` (`&T`, `'_`) the lifetime `next` returns. Fn-pointer types
/// and free fns have no `self` elision rule, so the re-entry fn and floor alias must name every
/// lifetime.
fn fill_elided_lifetimes(ty: &mut Type, next: &mut dyn FnMut() -> Lifetime) {
    struct Fill<'a>(&'a mut dyn FnMut() -> Lifetime);
    impl syn::visit_mut::VisitMut for Fill<'_> {
        fn visit_type_reference_mut(&mut self, tr: &mut TypeReference) {
            if tr.lifetime.as_ref().map_or(true, |l| l.ident == "_") {
                tr.lifetime = Some((self.0)());
            }
            self.visit_type_mut(&mut tr.elem);
        }

        fn visit_lifetime_mut(&mut self, l: &mut Lifetime) {
            if l.ident == "_" {
                *l = (self.0)();
            }
        }
    }
    syn::visit_mut::VisitMut::visit_type_mut(&mut Fill(next), ty);
}

fn distinct_lifetimes_in(tys: impl Iterator<Item = Type>) -> Vec<Lifetime> {
    struct Collector(Vec<Lifetime>);
    impl<'ast> syn::visit::Visit<'ast> for Collector {
        fn visit_lifetime(&mut self, l: &'ast Lifetime) {
            if l.ident != "_" && l.ident != "static" && !self.0.iter().any(|s| s.ident == l.ident) {
                self.0.push(l.clone());
            }
        }
    }
    let mut c = Collector(Vec::new());
    for ty in tys {
        syn::visit::Visit::visit_type(&mut c, &ty);
    }
    c.0
}

/// The type/const generic args of `impl_`'s trait (none for an inherent impl):
/// `impl Cast<i64> for A` gives `[i64]`.
fn impl_trait_args(impl_: &ItemImpl) -> Vec<GenericArgument> {
    impl_
        .trait_
        .as_ref()
        .map(|(_, path, _)| nonlifetime_path_args(&path.segments.last().unwrap().arguments))
        .unwrap_or_default()
}

/// The type/const generic args of a path's last segment, without lifetimes or associated-type
/// constraints: the marker and alias arguments for a trait path.
fn nonlifetime_path_args(args: &PathArguments) -> Vec<GenericArgument> {
    match args {
        PathArguments::AngleBracketed(ab) => ab
            .args
            .iter()
            .filter(|a| matches!(a, GenericArgument::Type(_) | GenericArgument::Const(_)))
            .cloned()
            .collect(),
        _ => Vec::new(),
    }
}

fn sig_has_impl_trait_input(sig: &Signature) -> bool {
    sig.inputs.iter().any(
        |i| matches!(i, FnArg::Typed(PatType { ty, .. }) if matches!(&**ty, Type::ImplTrait(_))),
    )
}

/// True iff the return type mentions `impl Trait`. Such a method has no nameable fn-pointer type
/// (`fn(...) -> impl Trait` is E0562), so re-entry cannot carry it. Used to reject it early.
pub(crate) fn sig_has_impl_trait_output(sig: &Signature) -> bool {
    matches!(&sig.output, ReturnType::Type(_, t)
        if type_has(t, &|t| matches!(t, Type::ImplTrait(_))))
}

/// True iff the method has its own type/const generics or an argument-position `impl Trait`.
/// A programmatic caller's erased trait must keep its methods non-generic for every floor to
/// register. Semver-committed.
fn method_is_generic(sig: &Signature) -> bool {
    sig.generics
        .params
        .iter()
        .any(|p| !matches!(p, GenericParam::Lifetime(_)))
        || sig_has_impl_trait_input(sig)
}

/// Whether a re-entry registration for `sibling`, a generic method of a `#[decycle]` trait, can
/// be named inside the body of `current`.
///
/// A registration must spell the callee's method generics: the marker key and the `Re` fn item
/// are instantiated at them, and the fingerprint folds their layout. The registering scope has
/// only `current`'s method generics. So the answer is yes only when `sibling` declares the same
/// ones: same order, kinds, idents, bounds and where-clause. A cycle that threads one generic
/// method through its traits has this shape (`Ca::step<T: Copy>` calling `Cb::step<T: Copy>`).
///
/// Everything else cannot be named and stays skipped:
///
/// * a sibling declared differently (`cb<U: Clone>` reached from `ca<T: Copy>`);
/// * a generic sibling reached from a non-generic method. Nothing in scope names its type
///   argument, so the floor keeps its fail-closed panic;
/// * an input-position `impl Trait` on either side. It desugars to a fresh `ImplTrait{N}` per
///   impl copy, which no other scope can spell.
///
/// A bound that mentions `Self` also disqualifies the sibling: that `Self` is the callee's, so
/// the caller cannot discharge it.
fn sibling_method_generics_nameable(current: &Signature, sibling: &Signature) -> bool {
    if sig_has_impl_trait_input(current) || sig_has_impl_trait_input(sibling) {
        return false;
    }
    let nonlifetime = |sig: &Signature| -> Vec<String> {
        sig.generics
            .params
            .iter()
            .filter(|p| !matches!(p, GenericParam::Lifetime(_)))
            .map(|p| param_decl(p, DeclBounds::Keep).to_string())
            .collect()
    };
    if nonlifetime(current) != nonlifetime(sibling) {
        return false;
    }
    let where_of = |sig: &Signature| -> String {
        sig.generics
            .where_clause
            .as_ref()
            .map(|wc| quote!(#wc).to_string())
            .unwrap_or_default()
    };
    if where_of(current) != where_of(sibling) {
        return false;
    }
    !generics_mention_self(&sibling.generics)
}

/// True iff `Self` appears anywhere in `generics` (a param bound or a where-predicate).
fn generics_mention_self(generics: &Generics) -> bool {
    struct Find(bool);
    impl<'ast> syn::visit::Visit<'ast> for Find {
        fn visit_path(&mut self, p: &'ast Path) {
            if p.segments.first().is_some_and(|s| s.ident == "Self") {
                self.0 = true;
            }
            syn::visit::visit_path(self, p);
        }
    }
    let mut f = Find(false);
    syn::visit::Visit::visit_generics(&mut f, generics);
    f.0
}

/// One cyclic `where`-predicate to register a re-entry for: the target type, the cyclic trait's
/// ident, and its non-lifetime args. `binder` holds the fresh-renamed HRTB lifetimes of
/// `for<'a> B<'a>: Cb` or `B: for<'a> Cb<'a>`, and is empty for an ordinary bound. The
/// register-once fn declares them as generics, so `target`'s lifetimes are in scope.
#[derive(Clone)]
struct CyclicBound {
    binder: Vec<GenericParam>,
    target: Type,
    trait_ident: Ident,
    targs: Vec<GenericArgument>,
}

/// Renames an HRTB binder's lifetimes to fresh `'__dcl_hr_N` names, so they never clash with the
/// impl's lifetimes in the register-once fn. Returns the new params and a rename map for the
/// target. Binder bounds are dropped: only the target uses the lifetimes, the registry key
/// erases lifetimes, and an unused fn lifetime param is legal.
fn fresh_binder_lifetimes<'a>(
    binders: impl IntoIterator<Item = &'a BoundLifetimes>,
    counter: &mut usize,
) -> (Vec<GenericParam>, HashMap<String, Lifetime>) {
    let mut params = Vec::new();
    let mut rename = HashMap::new();
    for bl in binders {
        for gp in &bl.lifetimes {
            if let GenericParam::Lifetime(l) = gp {
                let fresh = Lifetime::new(&format!("'__dcl_hr_{}", *counter), l.lifetime.span());
                *counter += 1;
                rename.insert(l.lifetime.to_string(), fresh.clone());
                params.push(GenericParam::Lifetime(LifetimeParam::new(fresh)));
            }
        }
    }
    (params, rename)
}

/// The impl's cyclic `where`-predicates: each bare decycle-trait bound whose target is a cycle
/// participant (`ranked_target`) but not a bare type parameter.
///
/// A bare-param target is skipped: its original-trait obligation cannot be proved inside the
/// rank-rewritten impl. Rule 1 of the callee's own frames covers it instead. A target that is no
/// participant (`u8: Cb`, or a path such as `crate::p1::B: Cb`) is skipped too. It is a premise
/// that `remove_cyclic_bounds` keeps as a side bound, not an edge. As an edge it would find no
/// impl, fail `reachable_side_bounds_ok`, and leave re-entry fns unregistered.
///
/// An HRTB binder is fresh-renamed and returned, so the register-once fn can declare it (E0261).
///
/// Every bare `Self` in the target becomes the impl's self type, because every consumer reads it
/// from outside the impl. `reachable_side_bounds_ok` unifies the target with impl self types,
/// and nothing unifies with the path `Self`. The free register-once fn has no `Self` (E0411).
fn cyclic_where_bounds(impl_: &ItemImpl, replacing_table: &Table) -> Vec<CyclicBound> {
    let param_idents = crate::names::type_param_idents(&impl_.generics);
    let mut out = Vec::new();
    let self_heads = cycle_self_heads(replacing_table);
    let mut hr_counter = 0usize; // distinct fresh names across all HRTB bounds of this impl
    for pt in crate::names::type_predicates(&impl_.generics) {
        if ranked_target(&pt.bounded_ty, &self_heads, &param_idents) == Some(Target::Param) {
            continue;
        }
        for b in &pt.bounds {
            let TypeParamBound::Trait(tb) = b else {
                continue;
            };
            if !names_table_trait(&tb.path, replacing_table) {
                continue;
            }
            let seg = &tb.path.segments[0];
            // Rename both the predicate binder and the bound binder.
            let (binder, rename) = fresh_binder_lifetimes(
                pt.lifetimes.iter().chain(tb.lifetimes.iter()),
                &mut hr_counter,
            );
            let mut target = subst_bare_self_in_type(&pt.bounded_ty, &impl_.self_ty);
            // A premise, not an edge. A wrapper peel kept whole is an edge.
            if ranked_target(&target, &self_heads, &param_idents).is_none() {
                continue;
            }
            if !rename.is_empty() {
                syn::visit_mut::VisitMut::visit_type_mut(
                    &mut crate::premise_flow::RenameLifetimes(&rename),
                    &mut target,
                );
            }
            out.push(CyclicBound {
                binder,
                target,
                trait_ident: seg.ident.clone(),
                targs: nonlifetime_path_args(&seg.arguments),
            });
        }
    }
    out
}

fn type_param_is_maybe_unsized(tp: &TypeParam, where_clause: Option<&WhereClause>) -> bool {
    let is_maybe = |bounds: &Punctuated<TypeParamBound, Token![+]>| {
        bounds.iter().any(|b| {
            matches!(
                b,
                TypeParamBound::Trait(TraitBound {
                    modifier: TraitBoundModifier::Maybe(_),
                    ..
                })
            )
        })
    };
    is_maybe(&tp.bounds)
        || where_clause
            .into_iter()
            .flat_map(|wc| &wc.predicates)
            .any(|pred| {
                matches!(pred, WherePredicate::Type(pt) if is_maybe(&pt.bounds)
                    && matches!(&pt.bounded_ty, Type::Path(TypePath { qself: None, path })
                        if path.is_ident(&tp.ident)))
            })
}

/// A const-generic value is folded into the fingerprint only when its type is a primitive that
/// casts `as u64`. Truncation and sign extension are deterministic. Anything else is skipped.
fn const_param_ty_foldable(ty: &Type) -> bool {
    const FOLDABLE: &[&str] = &[
        "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize",
        "bool", "char",
    ];
    matches!(ty, Type::Path(TypePath { qself: None, path })
        if FOLDABLE.iter().any(|p| path.is_ident(p)))
}

/// True iff `ty` is syntactically unsized: a trait object, a slice, or `str`. `size_of` on it
/// would not compile, so `fingerprint_expr` skips the target's layout. Pass the same value at
/// every call site so registration and floor keys agree. Semver-committed.
fn is_syntactically_unsized(ty: &Type) -> bool {
    match ty {
        Type::TraitObject(_) => true,
        Type::Slice(_) => true,
        Type::Path(TypePath { qself: None, path }) => path.is_ident("str"),
        _ => false,
    }
}

/// The idents of `generics`' type params that are declared `?Sized` (inline or in the
/// where-clause).
fn maybe_unsized_type_params(generics: &Generics) -> HashSet<Ident> {
    generics
        .params
        .iter()
        .filter_map(|p| match p {
            GenericParam::Type(tp)
                if type_param_is_maybe_unsized(tp, generics.where_clause.as_ref()) =>
            {
                Some(tp.ident.clone())
            }
            _ => None,
        })
        .collect()
}

/// True iff `size_of::<ty>()` may fail to compile where `maybe_unsized` are the `?Sized` type
/// params: `ty` is syntactically unsized, or its size depends on a `?Sized` param
/// (`impl<T: ?Sized> Ca for Wrap<T>`).
///
/// It over-approximates on purpose: `Box<T>` with `T: ?Sized` is sized but counts here. That
/// only drops one layout fold from the key, which stays sound because every site keying the
/// same floor computes the flag the same way. The opposite mistake is a compile error.
fn type_may_be_unsized(ty: &Type, maybe_unsized: &HashSet<Ident>) -> bool {
    if is_syntactically_unsized(ty) {
        return true;
    }
    match ty {
        Type::Path(TypePath { qself: None, path }) => {
            if let Some(seg) = path.segments.last() {
                if path.segments.len() == 1
                    && matches!(seg.arguments, PathArguments::None)
                    && maybe_unsized.contains(&seg.ident)
                {
                    return true;
                }
                if let PathArguments::AngleBracketed(ab) = &seg.arguments {
                    return ab.args.iter().any(|a| {
                        matches!(a, GenericArgument::Type(t) if type_may_be_unsized(t, maybe_unsized))
                    });
                }
            }
            false
        }
        // A tuple is unsized exactly when its LAST element is.
        Type::Tuple(t) => t
            .elems
            .last()
            .is_some_and(|e| type_may_be_unsized(e, maybe_unsized)),
        Type::Paren(p) => type_may_be_unsized(&p.elem, maybe_unsized),
        Type::Group(g) => type_may_be_unsized(&g.elem, maybe_unsized),
        // References, raw pointers, arrays, fn pointers … are sized whatever they point at.
        _ => false,
    }
}

/// The `target_is_unsized` flag for every key of an impl's own floor: its leaf's `lookup` and
/// its rule-1 and bare-param `Self` registrations. All read the same impl, so they agree.
fn impl_self_may_be_unsized(impl_: &ItemImpl) -> bool {
    type_may_be_unsized(&impl_.self_ty, &maybe_unsized_type_params(&impl_.generics))
}

/// The same flag for a rule-2 cross-edge registration. Its target (`Wrap<u32>`) is spelled in
/// the registering impl, but its floor comes from the impl of `trait_ident` that serves it
/// (`impl<T: ?Sized> Ca for Wrap<T>`). The flag must be that impl's. Keyed on the spelling, a
/// concrete `Wrap<u32>` would fold a layout the generic floor omits, and the keys would never
/// meet.
///
/// Falls back to the spelling when no candidate matches (the caller then skips the
/// registration) or when candidates disagree.
fn bound_target_floor_is_unsized(
    target: &Type,
    trait_ident: &Ident,
    targs: &[GenericArgument],
    replacing_table: &Table,
) -> bool {
    let Some((_, _, impls)) = replacing_table.get(trait_ident) else {
        return is_syntactically_unsized(target);
    };
    let mut decision: Option<bool> = None;
    for cand in impls.iter().filter(|cand| head_may_match(cand, target)) {
        let pattern_vars = crate::names::type_param_idents(&cand.generics);
        let cand_targs = impl_trait_args(cand);
        if crate::unify::unify_obligation(&pattern_vars, &cand.self_ty, &cand_targs, target, targs)
            .is_none()
        {
            continue;
        }
        let d = impl_self_may_be_unsized(cand);
        match decision {
            None => decision = Some(d),
            Some(prev) if prev != d => return is_syntactically_unsized(target),
            _ => {}
        }
    }
    decision.unwrap_or_else(|| is_syntactically_unsized(target))
}

/// True iff every `s_ident` among `tys` sits directly behind `&`/`&mut`. `Vec<S>` or `(S, S)`
/// need `S: Sized` even behind a reference. Only then may the alias's and re-entry fn's `S` be
/// `?Sized`: `impl Ca for str` works for `fn ca(&self)`, but a by-value `Self` needs `S: Sized`,
/// as on the original trait method.
fn s_ident_only_behind_ref<'a>(tys: impl Iterator<Item = &'a Type>, s_ident: &Ident) -> bool {
    struct Check<'a> {
        s_ident: &'a Ident,
        unsafe_found: bool,
    }
    fn is_bare_ident(ty: &Type, ident: &Ident) -> bool {
        matches!(ty, Type::Path(TypePath { qself: None, path }) if path.is_ident(ident))
    }
    impl<'a, 'ast> syn::visit::Visit<'ast> for Check<'a> {
        fn visit_type(&mut self, ty: &'ast Type) {
            if let Type::Reference(r) = ty {
                if is_bare_ident(&r.elem, self.s_ident) {
                    return; // a bare `&S`/`&mut S`: fine
                }
            } else if is_bare_ident(ty, self.s_ident) {
                self.unsafe_found = true;
                return;
            }
            syn::visit::visit_type(self, ty);
        }
    }
    let mut c = Check {
        s_ident,
        unsafe_found: false,
    };
    for ty in tys {
        syn::visit::Visit::visit_type(&mut c, ty);
    }
    !c.unsafe_found
}

/// True iff any of `tys` contains a `<T as Trait>::Assoc` projection. The alias emits its
/// `S: <ranked trait>` where-clause only then. Without a projection the alias may mask out a
/// trait param such as `T`, and the bound would name an undeclared param (E0412).
fn any_type_has_projection<'a>(mut tys: impl Iterator<Item = &'a Type>) -> bool {
    tys.any(|ty| type_has(ty, &|t| matches!(t, Type::Path(tp) if tp.qself.is_some())))
}

/// Builds the layout fingerprint for one registry key: a fold over the size and align of the
/// target and every type generic argument, plus each foldable const argument. `type_name` alone
/// is not unique (two closures in one fn share a name), so this keeps instantiations with
/// different layouts on distinct keys. `?Sized` type params are skipped, and the target is
/// folded unless `target_is_unsized`.
///
/// A programmatic caller must build each hand-emitted registration's fingerprint with this fn
/// and the floor's arguments: `(decycle, target, is_syntactically_unsized(target),
/// trait_generics, targs, Some(&method_sig.generics))`. Semver-committed.
pub fn fingerprint_expr(
    decycle: &Path,
    target: &TokenStream,
    target_is_unsized: bool,
    trait_generics: &Generics,
    targs: &[GenericArgument],
    method_generics: Option<&Generics>,
) -> TokenStream {
    let mut expr = quote!(#decycle::__reentry::FP_SEED);
    let fold_layout = |acc: TokenStream, ty: TokenStream| {
        quote!(#decycle::__reentry::fp_fold(
            #acc,
            ::core::mem::size_of::<#ty>(),
            ::core::mem::align_of::<#ty>()
        ))
    };
    if !target_is_unsized {
        expr = fold_layout(expr, target.clone());
    }
    let tparams: Vec<&GenericParam> = trait_generics
        .params
        .iter()
        .filter(|p| !matches!(p, GenericParam::Lifetime(_)))
        .collect();
    // The zip is total: a `#[decycle]` trait may not declare a parameter default
    // (`check_no_defaulted_trait_generics`). With a default, a use site could omit an argument,
    // and two instantiations differing only there would share a key.
    for (param, arg) in tparams.iter().zip(targs.iter()) {
        match (param, arg) {
            (GenericParam::Type(tp), GenericArgument::Type(t))
                if !type_param_is_maybe_unsized(tp, trait_generics.where_clause.as_ref()) =>
            {
                expr = fold_layout(expr, quote!(#t));
            }
            (GenericParam::Const(cp), GenericArgument::Const(e))
                if const_param_ty_foldable(&cp.ty) =>
            {
                expr = quote!(#decycle::__reentry::fp_fold_word(#expr, (#e) as u64));
            }
            _ => {}
        }
    }
    for p in method_generics.iter().flat_map(|g| g.params.iter()) {
        match p {
            GenericParam::Type(tp)
                if !type_param_is_maybe_unsized(
                    tp,
                    method_generics.and_then(|g| g.where_clause.as_ref()),
                ) =>
            {
                let i = &tp.ident;
                expr = fold_layout(expr, quote!(#i));
            }
            GenericParam::Const(cp) if const_param_ty_foldable(&cp.ty) => {
                let i = &cp.ident;
                expr = quote!(#decycle::__reentry::fp_fold_word(#expr, (#i) as u64));
            }
            _ => {}
        }
    }
    expr
}

/// True iff the impl has a cyclic bound on a bare type parameter (`impl<T: Cb>` or
/// `where T: Cb`). Rule 1 skips such impls. Its `Self: T` registration would need `T: Cb`, but
/// the rank-rewritten frame has only `T: CbRanked<Rank>` (E0277).
fn impl_has_bare_param_cyclic_bound(impl_: &ItemImpl, replacing_table: &Table) -> bool {
    let is_cyclic = |bounds: &Punctuated<TypeParamBound, Token![+]>| {
        bounds.iter().any(|b| {
            matches!(b, TypeParamBound::Trait(tb) if names_table_trait(&tb.path, replacing_table))
        })
    };
    let param_idents = crate::names::type_param_idents(&impl_.generics);
    impl_.generics.type_params().any(|tp| is_cyclic(&tp.bounds))
        || crate::names::type_predicates(&impl_.generics).any(|pt| {
            matches!(&pt.bounded_ty, Type::Path(TypePath { qself: None, path })
                if path.segments.len() == 1 && param_idents.contains(&path.segments[0].ident))
                && is_cyclic(&pt.bounds)
        })
}

// ---------------------------------------------------------------------------------------------
// Side-bound reachability. A re-entry fn's `S: T` obligation resolves through the real impls:
// `impl<T: Clone> Ca for A<T> where B<T>: Cb` needs `B<T>: Cb`, whose impl may need
// `T: Default`. So a registration is safe only when every non-cyclic bound reachable through
// the impl's cyclic-bound graph is among the registering impl's own bounds. The check is
// syntactic and fails closed: the caller then skips the registration, rather than emit one that
// does not compile. Another frame may register the same fn. `coverage` adds the registrations
// that frames further up can make, and where no frame on some descent does, it reports the bound
// at compile time, since a run past the floor through it would panic.
// ---------------------------------------------------------------------------------------------

/// Rewrites projection targets to concrete types per the caller's `also_rank` normalize rules,
/// before ranking. A cross-edge on a projection like `<G as EmptyGroup>::Fill<Substruct>` is
/// invisible to the unifier and to `TraitReplacer`. The caller knows the concrete equal
/// (`Group<Substruct,O,C>`) and passes the pair. Both sides are ground types, so a string
/// comparison matches them.
struct NormalizeTargets<'a> {
    rules: &'a [(Type, Type)],
}

impl syn::visit_mut::VisitMut for NormalizeTargets<'_> {
    fn visit_type_mut(&mut self, ty: &mut Type) {
        for (from, to) in self.rules {
            if quote!(#ty).to_string() == quote!(#from).to_string() {
                *ty = to.clone();
                return; // do not descend into the replacement
            }
        }
        syn::visit_mut::visit_type_mut(self, ty);
    }
}

fn normalize_obligation_targets(impl_: &mut ItemImpl, rules: &[(Type, Type)]) {
    if rules.is_empty() {
        return;
    }
    syn::visit_mut::VisitMut::visit_generics_mut(
        &mut NormalizeTargets { rules },
        &mut impl_.generics,
    );
}

/// One side bound as the registration check reads it. `key` is what it compares: the bound with
/// `Self` read as the impl's self type and the names its `for<..>` binds made canonical, so that
/// `for<'x> &'x T: Debug` and `for<'y> &'y T: Debug` are one bound. `written` is the bound with
/// the names the user chose, for an error.
struct SideBound {
    key: String,
    written: TokenStream,
}

/// The side bound `bt: tb` under the predicate's binder `binder`, in the terms of the impl whose
/// self type is `self_ty`, with `subst` applied to `bt` and to `tb`'s generic arguments. Otherwise
/// a sibling's `X: Fixed<Y>` could string-match a different `u8: Fixed<Y>` on the registering impl
/// once both bounded types read `u8`. The registering impl's own side passes `None`: it already
/// reads in its own terms.
///
/// The binder's names are made canonical before `subst`, so a substituted type cannot capture
/// them. In `written` they are the user's again, except one the substituted bound uses freely or
/// `avoid` holds (the registering impl's lifetimes), which gets a new name: the reached
/// `for<'x> &'x A: Debug` with `A = &'x str` is written `for<'x1> &'x1 &'x str: Debug`. The key
/// drops a top-level leading `::`, so `::core::fmt::Debug` and `core::fmt::Debug` are one bound;
/// nested paths keep theirs.
fn side_bound(
    bt: &Type,
    binder: Option<&BoundLifetimes>,
    tb: &TraitBound,
    self_ty: &Type,
    subst: Option<&Subst>,
    avoid: &HashSet<String>,
) -> SideBound {
    use syn::visit_mut::VisitMut;
    let (mut bt, mut tb) = (bt.clone(), tb.clone());
    let mut resolve = crate::premise_flow::SelfAs(self_ty);
    resolve.visit_type_mut(&mut bt);
    resolve.visit_trait_bound_mut(&mut tb);
    let bound: Vec<Lifetime> = binder
        .into_iter()
        .chain(tb.lifetimes.as_ref())
        .flat_map(|bl| &bl.lifetimes)
        .filter_map(|p| match p {
            GenericParam::Lifetime(l) => Some(l.lifetime.clone()),
            _ => None,
        })
        .collect();
    tb.lifetimes = None;
    let leading_colon = tb.path.leading_colon.take();
    let canonical: Vec<Lifetime> = (0..bound.len())
        .map(|k| Lifetime::new(&format!("'__decycle_b{k}"), Span::call_site()))
        .collect();
    let renames = |from: &[Lifetime], to: &[Lifetime]| -> HashMap<String, Lifetime> {
        from.iter()
            .map(ToString::to_string)
            .zip(to.iter().cloned())
            .collect()
    };
    let to_canonical = renames(&bound, &canonical);
    let mut rename = crate::premise_flow::RenameLifetimes(&to_canonical);
    rename.visit_type_mut(&mut bt);
    rename.visit_trait_bound_mut(&mut tb);
    if let Some(s) = subst {
        bt = crate::unify::substitute(&bt, s);
        for seg in tb.path.segments.iter_mut() {
            if let PathArguments::AngleBracketed(ab) = &mut seg.arguments {
                for arg in ab.args.iter_mut() {
                    if let GenericArgument::Type(t) = arg {
                        *t = crate::unify::substitute(t, s);
                    }
                }
            }
        }
    }
    let key = if canonical.is_empty() {
        format!("{} : {}", quote!(#bt), quote!(#tb))
    } else {
        format!(
            "for < {} > {} : {}",
            quote!(#(#canonical),*),
            quote!(#bt),
            quote!(#tb)
        )
    };
    let mut free = crate::unify::Names::default();
    syn::visit::Visit::visit_type(&mut free, &bt);
    syn::visit::Visit::visit_trait_bound(&mut free, &tb);
    let mut taken: HashSet<String> = free.lifetimes.iter().chain(avoid).cloned().collect();
    let bound: Vec<Lifetime> = bound
        .iter()
        .map(|b| {
            if !taken.contains(&b.to_string()) {
                return b.clone();
            }
            let fresh = (1..)
                .map(|n| format!("{b}{n}"))
                .find(|c| !taken.contains(c) && !bound.iter().any(|o| o.to_string() == *c))
                .unwrap();
            taken.insert(fresh.clone());
            Lifetime::new(&fresh, b.span())
        })
        .collect();
    let from_canonical = renames(&canonical, &bound);
    let mut rename = crate::premise_flow::RenameLifetimes(&from_canonical);
    rename.visit_type_mut(&mut bt);
    rename.visit_trait_bound_mut(&mut tb);
    tb.path.leading_colon = leading_colon;
    let written = if bound.is_empty() {
        quote!(#bt: #tb)
    } else {
        quote!(for<#(#bound),*> #bt: #tb)
    };
    SideBound { key, written }
}

/// The key of the side bound `bt: tb` of the impl whose self type is `self_ty`, as `side_bound`
/// spells it.
fn side_bound_key(bt: &Type, tb: &TraitBound, self_ty: &Type) -> String {
    side_bound(bt, None, tb, self_ty, None, &HashSet::new()).key
}

/// `generics`' non-cyclic ("side") trait bounds, optionally substituted, with `Self` read as
/// `self_ty`. Used for the registering impl's own facts (`subst = None`) and for what a reached
/// impl needs (`subst = Some(..)`, with the registering impl's lifetimes in `avoid`).
///
/// A relaxed bound (`T: ?Sized`) removes a requirement rather than adding one, so it is skipped
/// on both sides. Otherwise a reached `impl<T: ?Sized>` would demand `u32 : ?Sized` from the
/// registering impl, which never states it.
fn side_bounds(
    generics: &Generics,
    self_ty: &Type,
    replacing_table: &Table,
    subst: Option<&Subst>,
    avoid: &HashSet<String>,
) -> Vec<SideBound> {
    let g = remove_cyclic_bounds(generics, replacing_table, false);
    let mut out = Vec::new();
    for (ty, binder, bounds) in g
        .type_params()
        .map(|tp| (parse_quote!(#{&tp.ident}), None, &tp.bounds))
        .chain(
            crate::names::type_predicates(&g)
                .map(|pt| (pt.bounded_ty.clone(), pt.lifetimes.as_ref(), &pt.bounds)),
        )
    {
        for b in bounds {
            if let TypeParamBound::Trait(tb) = b {
                if !matches!(tb.modifier, TraitBoundModifier::Maybe(_)) {
                    out.push(side_bound(&ty, binder, tb, self_ty, subst, avoid));
                }
            }
        }
    }
    out
}

/// The keys of `impl_`'s own side bounds, in its own terms.
fn own_side_keys(impl_: &ItemImpl, replacing_table: &Table) -> HashSet<String> {
    side_bounds(
        &impl_.generics,
        &impl_.self_ty,
        replacing_table,
        None,
        &HashSet::new(),
    )
    .into_iter()
    .map(|b| b.key)
    .collect()
}

/// Applies `subst` to each type argument in `targs`, so a reached bound's trait args follow its
/// target during the walk.
fn apply_targs_subst(targs: &[GenericArgument], subst: &Subst) -> Vec<GenericArgument> {
    targs
        .iter()
        .map(|g| match g {
            GenericArgument::Type(t) => GenericArgument::Type(crate::unify::substitute(t, subst)),
            other => other.clone(),
        })
        .collect()
}

/// Cap on the distinct obligations `reachable_side_bounds` visits. A regular bound system closes
/// after about one obligation per (impl, bound) shape; the test suite peaks at 23. Reaching the
/// cap means a growing bound whose obligations never repeat. The walk would run until its
/// deepening `syn` types overflow the proc-macro stack (SIGSEGV), so abort instead.
const REACHABLE_OBLIGATIONS_CAP: usize = 1000;

/// What `reachable_side_bounds` found.
enum Reach {
    /// Every side bound reached is among the registering impl's own.
    Stated,
    /// The walk closed, and the registering impl does not state these, in its own terms.
    Missing(Vec<TokenStream>),
    /// The walk could not be finished syntactically: no matching impl, or an impl type parameter
    /// left unresolved. With the obligation no impl matches for every value of the registering
    /// impl's parameters, in the registering impl's terms (`B: Tr<V>` beside
    /// `impl<T> Tr<(T, u8)> for B`).
    Unknown(Option<Box<(Ident, Type, Vec<GenericArgument>)>>),
}

/// Whether every non-cyclic bound reachable through `target_ty: target_trait`'s cyclic-bound
/// graph is among `registering_impl`'s own bounds. See `reachable_side_bounds`.
fn reachable_side_bounds_ok(
    registering_impl: &ItemImpl,
    target_ty: &Type,
    target_trait: &Ident,
    target_targs: &[GenericArgument],
    replacing_table: &Table,
) -> bool {
    let cached = WALKS.with(|walks| {
        let walks = walks.borrow();
        let walks = walks.as_ref()?;
        let key = walk_key(target_trait, target_ty, target_targs);
        walks.get(&key).cloned()
    });
    let needed = match cached {
        Some(needed) => needed,
        None => {
            let needed = reachable_side_bound_keys(
                registering_impl,
                target_ty,
                target_trait,
                target_targs,
                replacing_table,
            )
            .map(std::rc::Rc::new);
            WALKS.with(|walks| {
                if let Some(walks) = walks.borrow_mut().as_mut() {
                    walks.insert(
                        walk_key(target_trait, target_ty, target_targs),
                        needed.clone(),
                    );
                }
            });
            needed
        }
    };
    let Some(needed) = needed else {
        return false;
    };
    if needed.is_empty() {
        return true;
    }
    let own = own_side_keys(registering_impl, replacing_table);
    needed.iter().all(|k| own.contains(k))
}

/// Whether the header of `cand` may match an obligation on `ty`, by the last segment of the two
/// paths alone. A quick test before the real match (`unify::unify_obligation`), which compares a
/// path segment by segment: one whose last idents differ cannot match, unless the header's is a
/// bare type parameter.
fn head_may_match(cand: &ItemImpl, ty: &Type) -> bool {
    let last = |t: &Type| match t {
        Type::Path(TypePath { qself: None, path }) => path.segments.last().map(|s| s.ident.clone()),
        _ => None,
    };
    match (last(&cand.self_ty), last(ty)) {
        (Some(c), Some(t)) if c != t => {
            matches!(&*cand.self_ty, Type::Path(TypePath { qself: None, path })
                if path.segments.len() == 1
                    && cand.generics.type_params().any(|tp| tp.ident == c))
        }
        _ => true,
    }
}

/// The key of a walk of `reachable_side_bounds` in `WALKS`: what it depends on besides the table.
fn walk_key(target_trait: &Ident, target_ty: &Type, target_targs: &[GenericArgument]) -> String {
    format!(
        "{}|{}|{}",
        target_trait,
        quote!(#target_ty),
        quote!(#(#target_targs),*)
    )
}

/// By `walk_key`: the keys of the side bounds a walk of `reachable_side_bounds` needs, or `None`
/// when it cannot be finished.
type Walks = HashMap<String, Option<std::rc::Rc<Vec<String>>>>;

thread_local! {
    /// The walks so far, while `WalkCache` is held. A walk depends on the table and on its target
    /// only, not on the registering impl: that impl's own bounds are compared after.
    static WALKS: std::cell::RefCell<Option<Walks>> = const { std::cell::RefCell::new(None) };
}

/// Memoizes `reachable_side_bounds_ok`'s walks while it is held. Only where the table does not
/// change.
struct WalkCache;

impl WalkCache {
    fn hold() -> Self {
        WALKS.with(|walks| *walks.borrow_mut() = Some(HashMap::new()));
        WalkCache
    }
}

impl Drop for WalkCache {
    fn drop(&mut self) {
        WALKS.with(|walks| *walks.borrow_mut() = None);
    }
}

/// The keys of every side bound the walk of `reachable_side_bounds` from `target_ty: target_trait`
/// needs, in the terms of the target, or `None` when that walk finds `Reach::Unknown`.
fn reachable_side_bound_keys(
    registering_impl: &ItemImpl,
    target_ty: &Type,
    target_trait: &Ident,
    target_targs: &[GenericArgument],
    replacing_table: &Table,
) -> Option<Vec<String>> {
    let mut visited: HashSet<String> = Default::default();
    let mut queue: std::collections::VecDeque<(Ident, Type, Vec<GenericArgument>)> =
        Default::default();
    queue.push_back((
        target_trait.clone(),
        target_ty.clone(),
        target_targs.to_vec(),
    ));
    let mut needed: Vec<String> = Vec::new();
    let mut have: HashSet<String> = HashSet::new();
    while let Some((trait_ident, ty, targs)) = queue.pop_front() {
        if !visited.insert(walk_key(&trait_ident, &ty, &targs)) {
            continue;
        }
        if visited.len() > REACHABLE_OBLIGATIONS_CAP {
            // The full walk reports it.
            reachable_side_bounds(
                registering_impl,
                target_ty,
                target_trait,
                target_targs,
                replacing_table,
            );
            return None;
        }
        let (_, _, impls) = replacing_table.get(&trait_ident)?;
        let mut matched_any = false;
        for cand in impls.iter().filter(|cand| head_may_match(cand, &ty)) {
            let pattern_vars = crate::names::type_param_idents(&cand.generics);
            let Some(subst) = crate::unify::unify_obligation(
                &pattern_vars,
                &cand.self_ty,
                &impl_trait_args(cand),
                &ty,
                &targs,
            ) else {
                continue;
            };
            if pattern_vars
                .iter()
                .any(|v| !subst.contains_key(&v.to_string()))
            {
                return None;
            }
            matched_any = true;
            for b in side_bounds(
                &cand.generics,
                &cand.self_ty,
                replacing_table,
                Some(&subst),
                &HashSet::new(),
            ) {
                if have.insert(b.key.clone()) {
                    needed.push(b.key);
                }
            }
            for cb in cyclic_where_bounds(cand, replacing_table) {
                queue.push_back((
                    cb.trait_ident,
                    crate::unify::substitute(&cb.target, &subst),
                    apply_targs_subst(&cb.targs, &subst),
                ));
            }
        }
        if !matched_any {
            return None;
        }
    }
    Some(needed)
}

/// The non-cyclic bounds reachable through `target_ty: target_trait`'s cyclic-bound graph that
/// `registering_impl` does not state.
///
/// Walks the graph breadth-first. At each `(trait, ty)` node it finds every impl of `trait`
/// whose self type unifies with `ty`, collects its side bounds in `registering_impl`'s terms,
/// and follows its cyclic bounds. Several matching impls need the union of their bounds.
/// `Reach::Unknown` as soon as something cannot be shown syntactically: no matching impl, or an
/// impl type param left unresolved.
fn reachable_side_bounds(
    registering_impl: &ItemImpl,
    target_ty: &Type,
    target_trait: &Ident,
    target_targs: &[GenericArgument],
    replacing_table: &Table,
) -> Reach {
    let own_side = own_side_keys(registering_impl, replacing_table);
    let own_lifetimes = crate::unify::Params::of(registering_impl).lifetimes;

    let mut visited: HashSet<(Ident, String)> = Default::default();
    let mut queue: std::collections::VecDeque<(Ident, Type, Vec<GenericArgument>)> =
        Default::default();
    queue.push_back((
        target_trait.clone(),
        target_ty.clone(),
        target_targs.to_vec(),
    ));
    let mut needed: Vec<SideBound> = Vec::new();

    while let Some((trait_ident, ty, targs)) = queue.pop_front() {
        // The key includes the trait args: obligations that differ only there are distinct.
        let key = (
            trait_ident.clone(),
            format!("{}|{}", quote!(#ty), quote!(#(#targs),*)),
        );
        if !visited.insert(key) {
            continue;
        }
        // A bound whose target grows along a cycle edge (`A<Vec<X>>: Tr<Vec<X>>` on
        // `impl<X> Tr<X> for A<X>`) never closes. Aborting rejects no working program: rustc
        // cannot compile such input either (E0275 in bounded mode, the recursion limit at
        // monomorphization in unbounded mode).
        if visited.len() > REACHABLE_OBLIGATIONS_CAP {
            let ty_str = quote!(#ty).to_string();
            let shown: String = if ty_str.chars().count() > 60 {
                format!("{}…", ty_str.chars().take(60).collect::<String>())
            } else {
                ty_str
            };
            abort!(
                &registering_impl.self_ty,
                "decycle: the cyclic where-bounds reachable from this impl never close — after {} distinct obligations the walk is still growing (currently proving `{}: {}<…>`); a bound's type argument grows along a cycle edge (a non-regular bound such as `A<Vec<X>>: Tr` on `impl<X> Tr for A<X>`), which no engine can break — rustc itself cannot monomorphize it",
                REACHABLE_OBLIGATIONS_CAP, shown, trait_ident;
                help = "make every cycle edge re-state the same instantiation (only the impl's own type parameters, unchanged, in the bound's arguments), or erase the growing argument behind one fixed type (e.g. a `&mut dyn …` stream) at the recursion boundary"
            );
        }
        let Some((_, _, impls)) = replacing_table.get(&trait_ident) else {
            return Reach::Unknown(None);
        };
        let mut matched_any = false;
        for cand in impls.iter().filter(|cand| head_may_match(cand, &ty)) {
            let pattern_vars = crate::names::type_param_idents(&cand.generics);
            let cand_targs = impl_trait_args(cand);
            let Some(subst) = crate::unify::unify_obligation(
                &pattern_vars,
                &cand.self_ty,
                &cand_targs,
                &ty,
                &targs,
            ) else {
                continue;
            };
            if pattern_vars
                .iter()
                .any(|v| !subst.contains_key(&v.to_string()))
            {
                return Reach::Unknown(None);
            }
            matched_any = true;
            needed.extend(side_bounds(
                &cand.generics,
                &cand.self_ty,
                replacing_table,
                Some(&subst),
                &own_lifetimes,
            ));
            for cb in cyclic_where_bounds(cand, replacing_table) {
                queue.push_back((
                    cb.trait_ident,
                    crate::unify::substitute(&cb.target, &subst),
                    apply_targs_subst(&cb.targs, &subst),
                ));
            }
        }
        if !matched_any {
            return Reach::Unknown(Some(Box::new((trait_ident, ty, targs))));
        }
    }
    let mut reported: HashSet<String> = HashSet::new();
    let missing: Vec<TokenStream> = needed
        .into_iter()
        .filter(|b| !own_side.contains(&b.key) && reported.insert(b.key.clone()))
        .map(|b| b.written)
        .collect();
    if missing.is_empty() {
        Reach::Stated
    } else {
        Reach::Missing(missing)
    }
}

/// The elision-normalized re-entry signature shape shared by the alias/re-entry emission
/// and the floor's instantiation site (both must agree on it exactly).
struct NormSig {
    /// Flattened `(pattern, type)` params; a receiver becomes a leading typed param. The
    /// pattern keeps `mut`, so use `arg_idents` for call arguments.
    params: Vec<(TokenStream, Type)>,
    /// Bare idents for call arguments, parallel to `params`.
    arg_idents: Vec<TokenStream>,
    output_ty: Option<Type>,
    /// Fresh names given to previously-elided input lifetimes.
    fresh: Vec<Lifetime>,
    /// The desugared, pattern-reduced signature (generics carry desugared `impl Trait` params).
    sig: Signature,
}

fn normalize_reentry_sig(tf: &TraitItemFn, s_ty: &Type, trait_path_full: &Path) -> NormSig {
    let orig_sig = &tf.sig;
    let mut sig = orig_sig.clone();
    replace_self(&mut sig, s_ty);
    desugar_impl_trait_inputs(&mut sig);
    for (ix, input) in sig.inputs.iter_mut().enumerate() {
        input.reduce_pat(ix);
    }

    let mut params: Vec<(TokenStream, Type)> = Vec::new();
    let mut arg_idents: Vec<TokenStream> = Vec::new();
    let mut recv_ref_slot = None;
    for input in &sig.inputs {
        match input {
            FnArg::Receiver(r) => {
                let ty = (*r.ty).clone();
                if r.reference.is_some() {
                    recv_ref_slot = Some(params.len());
                }
                params.push((quote!(__dcl_recv), ty));
                arg_idents.push(quote!(__dcl_recv));
            }
            FnArg::Typed(PatType { pat, ty, .. }) => {
                params.push((quote!(#pat), (**ty).clone()));
                let Pat::Ident(pat_ident) = pat.as_ref() else {
                    unreachable!("reduce_pat always leaves a bare Pat::Ident");
                };
                let ident = &pat_ident.ident;
                arg_idents.push(quote!(#ident));
            }
        }
    }
    let mut self_subst = SelfSubst::new(s_ty, trait_path_full);
    let mut fresh = Vec::new();
    for (_, ty) in params.iter_mut() {
        syn::visit_mut::VisitMut::visit_type_mut(&mut self_subst, ty);
        fill_elided_lifetimes(ty, &mut || {
            let lt = Lifetime::new(&format!("'__dcl{}", fresh.len()), Span::call_site());
            fresh.push(lt.clone());
            lt
        });
    }
    let mut output_ty: Option<Type> = match &sig.output {
        ReturnType::Type(_, t) => Some((**t).clone()),
        ReturnType::Default => None,
    };
    if let Some(t) = output_ty.as_mut() {
        syn::visit_mut::VisitMut::visit_type_mut(&mut self_subst, t);
        // The output's elided lifetimes are the reference receiver's, or else the one lifetime the
        // parameters name (resolved only when the output elides one).
        let mut resolved: Option<Lifetime> = None;
        fill_elided_lifetimes(t, &mut || {
            resolved
                .get_or_insert_with(|| match recv_ref_slot {
                    Some(ix) => match &params[ix].1 {
                        Type::Reference(tr) => tr.lifetime.clone().unwrap(),
                        _ => unreachable!("reference receiver flattens to a reference type"),
                    },
                    None => {
                        let named = distinct_lifetimes_in(params.iter().map(|(_, t)| t.clone()));
                        if named.len() == 1 {
                            named.into_iter().next().unwrap()
                        } else {
                            abort!(
                                orig_sig,
                                "cannot resolve the elided output lifetime for #[decycle] \
                                 unbounded re-entry; name the lifetime explicitly"
                            )
                        }
                    }
                })
                .clone()
        });
    }
    NormSig {
        params,
        arg_idents,
        output_ty,
        fresh,
        sig,
    }
}

/// Which of the trait's / method's type+const params (and `S`) the normalized fn-pointer
/// type actually mentions. A type alias rejects unused generics (E0091), so the alias
/// declares — and the floor instantiates — exactly this subset, in declaration order.
fn reentry_used_mask(
    trait_: &ItemTrait,
    norm: &NormSig,
    s_ident: &Ident,
) -> (bool, Vec<bool>, Vec<bool>) {
    let (used, _) = used_names(norm);
    let mask = |g: &Generics| -> Vec<bool> {
        type_const_idents(g)
            .iter()
            .map(|i| used.contains(&i.to_string()))
            .collect()
    };
    (
        used.contains(&s_ident.to_string()),
        mask(&trait_.generics),
        mask(&norm.sig.generics),
    )
}

/// The idents, and the lifetime names, that the parameter and output types of `norm` use (a
/// lifetime's ident counts as an ident too).
fn used_names(norm: &NormSig) -> (HashSet<String>, HashSet<String>) {
    #[derive(Default)]
    struct Used(HashSet<String>, HashSet<String>);
    impl<'ast> syn::visit::Visit<'ast> for Used {
        fn visit_ident(&mut self, i: &'ast Ident) {
            self.0.insert(i.to_string());
        }
        fn visit_lifetime(&mut self, l: &'ast Lifetime) {
            self.1.insert(l.ident.to_string());
            syn::visit::visit_lifetime(self, l);
        }
    }
    let mut used = Used::default();
    for ty in norm.params.iter().map(|(_, t)| t).chain(&norm.output_ty) {
        syn::visit::Visit::visit_type(&mut used, ty);
    }
    (used.0, used.1)
}

/// How the re-entry items inside `ranked_traits` name the original trait: `super::super::T`, or
/// the real trait's absolute path for a mock stand-in (`#[decycle(mock = path)]`,
/// `#[announce(mock = path)]`).
fn original_trait_path(trait_: &ItemTrait) -> Path {
    let trait_ident = &trait_.ident;
    let trait_args = trait_.generics.ty_generics();
    match mock_path(trait_) {
        Some(path) => parse_quote!(#path #trait_args),
        None => parse_quote!(super::super::#trait_ident #trait_args),
    }
}

/// Per trait and method: the `type_name` key marker ZST, the fn-pointer type alias (the only
/// transmute target the floor may name), and the full-height re-entry fn that calls the
/// original trait method. Emitted inside `ranked_traits`, where `super::super::T` is the real
/// trait; the dummy shadows one module up are not in scope.
fn emit_reentry_items(trait_: &ItemTrait, rank_loc: usize) -> TokenStream {
    let mut out = TokenStream::new();
    let trait_ident = &trait_.ident;
    let s_ident = name!("DclSelf");
    let s_ty: Type = parse_quote!(#s_ident);
    let trait_path_full = original_trait_path(trait_);
    // The alias body is a bare `fn(...)` type. A `Self::Assoc` in it is a projection, which
    // rustc resolves when the floor names the alias with a concrete `S`. Through the real trait
    // that goes through the final delegating impl, which needs the whole rank chain: the static
    // cycle the floor exists to break. The floor always sits inside
    // `impl XxxRanked<..., ()> for SelfTy`, which proves `S: XxxRanked<..., ()>` for `S = Self`.
    // So the alias projects through the ranked trait at rank `()` instead.
    let ranked_trait_ident = name!("{}Ranked", trait_ident);
    let ranked_args_at_leaf = trait_
        .generics
        .ty_generics()
        .insert(rank_loc, parse_quote!(()));
    let ranked_trait_path_leaf: Path = parse_quote!(#ranked_trait_ident #ranked_args_at_leaf);

    let mut self_subst = SelfSubst::new(&s_ty, &trait_path_full);
    let mut tg = trait_.generics.clone();
    syn::visit_mut::VisitMut::visit_generics_mut(&mut self_subst, &mut tg);
    let (trait_lts, trait_tycon) = split_lifetimes(&tg.params);
    let trait_where: Vec<&WherePredicate> = crate::names::where_predicates(&tg).collect();

    for tf in trait_fns(trait_) {
        let orig_sig = &tf.sig;
        // Re-entry needs a nameable fn-pointer type. Return-position `impl Trait` has none
        // (E0562), so abort with a clear message.
        if sig_has_impl_trait_output(orig_sig) {
            abort!(
                &orig_sig.output,
                "decycle: cannot build unbounded re-entry (`support_infinite_cycle = true`) for \
                 method `{}`: it returns `impl Trait`, whose erased fn-pointer type is not \
                 nameable. Return a concrete or boxed type (e.g. `Box<dyn Trait>`), or set \
                 `support_infinite_cycle = false` for this cycle.",
                orig_sig.ident
            );
        }
        let norm = normalize_reentry_sig(tf, &s_ty, &trait_path_full);
        // The same, but `Self::Assoc` projects through the ranked trait at the leaf. Used only
        // for the alias body; `#re` calls the real method and uses `norm`. Masks and fresh
        // lifetimes are the same either way.
        let norm_alias = normalize_reentry_sig(tf, &s_ty, &ranked_trait_path_leaf);
        let (s_used, tmask, mmask) = reentry_used_mask(trait_, &norm, &s_ident);
        let s_maybe_unsized = s_ident_only_behind_ref(
            norm.params
                .iter()
                .map(|(_, t)| t)
                .chain(norm.output_ty.as_ref()),
            &s_ident,
        );
        let (_, used_lts) = used_names(&norm);

        let (m_lts, m_tycon) = split_lifetimes(&norm.sig.generics.params);
        // `normalize_reentry_sig` substitutes only a bare `Self` in params and output. A
        // `Self::Assoc` in the copied method where-clause (`A: Spanned<Span = Self::SpanParam>`)
        // would stay a literal `Self`: E0411 in the free `#re` fn. Project it through the real
        // trait here (`<DclSelf as super::super::Tr>::SpanParam`). `#re`'s own where-clause has
        // `DclSelf: super::super::Tr`, so it resolves.
        let m_where: Vec<WherePredicate> = crate::names::where_predicates(&norm.sig.generics)
            .map(|w| {
                let mut w = w.clone();
                syn::visit_mut::VisitMut::visit_where_predicate_mut(&mut self_subst, &mut w);
                w
            })
            .collect();
        // Alias generics: used lifetimes, then S (if used), then used type/const params.
        let alias_lts: Vec<&GenericParam> = trait_lts
            .iter()
            .chain(&m_lts)
            .copied()
            .filter(|p| match p {
                GenericParam::Lifetime(l) => used_lts.contains(&l.lifetime.ident.to_string()),
                _ => false,
            })
            .collect();
        let alias_tycon: Vec<&GenericParam> = masked(&trait_tycon, &tmask)
            .chain(masked(&m_tycon, &mmask))
            .copied()
            .collect();
        let fresh = &norm.fresh;
        let m_ident = &norm.sig.ident;
        let mk = name!("__Mk_{}_{}", trait_ident, m_ident);
        let fa = name!("__Fp_{}_{}", trait_ident, m_ident);
        let re = name!("__Re_{}_{}", trait_ident, m_ident);
        let unsafety = &norm.sig.unsafety;
        let abi = &norm.sig.abi;
        let phantom_ty_idents: Vec<&Ident> = trait_tycon
            .iter()
            .chain(m_tycon.iter())
            .filter_map(|p| match p {
                GenericParam::Type(t) => Some(&t.ident),
                _ => None,
            })
            .collect();
        let param_pats: Vec<&TokenStream> = norm.arg_idents.iter().collect();
        let out_tokens = norm.output_ty.as_ref().map(|t| quote!(-> #t));
        let alias_param_tys: Vec<&Type> = norm_alias.params.iter().map(|(_, t)| t).collect();
        let alias_out_tokens = norm_alias.output_ty.as_ref().map(|t| quote!(-> #t));
        let alias_needs_bound = any_type_has_projection(
            alias_param_tys
                .iter()
                .copied()
                .chain(norm_alias.output_ty.as_ref()),
        );
        // The method params of the alias body; their bounds come from `norm_alias`. When the
        // alias projects through a method generic (`-> <A as Spanned>::Span`), naming it at the
        // floor needs `A: Spanned`, which `S: <ranked trait>` does not give.
        let (_, m_tycon_alias) = split_lifetimes(&norm_alias.sig.generics.params);
        // The alias declares the trait's and the method's type params with every bound stripped.
        // That breaks when a bound projects through one: `L: ErrorLogger<SpanOf<Atom>>` is
        // well-formed only under `Atom: Spanned`, and `Atom` is a trait param (E0277). So restate
        // the bounds of both sets. This is the ranked twin of
        // `structural::codegen::body_trait_where`.
        let mut alias_method_bounds: Vec<WherePredicate> = Vec::new();
        for p in alias_tycon.iter().chain(masked(&m_tycon_alias, &mmask)) {
            let GenericParam::Type(t) = p else { continue };
            // Drop a user `?Sized`: the declaration already relaxes the param, and a second
            // relaxation is E0203.
            let bounds: Punctuated<TypeParamBound, Token![+]> = t
                .bounds
                .iter()
                .filter(|b| {
                    !matches!(b, TypeParamBound::Trait(tb)
                        if matches!(tb.modifier, TraitBoundModifier::Maybe(_)))
                })
                .cloned()
                .collect();
            if bounds.is_empty() {
                continue;
            }
            let ident = &t.ident;
            let w: WherePredicate = parse_quote!(#ident: #bounds);
            // The two sets may overlap; write each predicate once.
            if !alias_method_bounds
                .iter()
                .any(|x| quote!(#x).to_string() == quote!(#w).to_string())
            {
                alias_method_bounds.push(w);
            }
        }
        let orig_margs = type_const_idents(&orig_sig.generics);
        let do_turbofish = !orig_margs.is_empty() && !sig_has_impl_trait_input(orig_sig);
        let call = quote! {
            <#s_ident as #trait_path_full>::#m_ident
            #(if do_turbofish) { ::<#(#orig_margs),*> }
            (#(#param_pats),*)
        };

        out.extend(quote! {
            #[allow(dead_code, non_camel_case_types)]
            #[doc(hidden)]
            pub struct #mk<#s_ident: ?::core::marker::Sized
                #(for p in &trait_tycon) {, #{param_decl(p, DeclBounds::Unsized)}}
                #(for p in &m_tycon) {, #{param_decl(p, DeclBounds::Unsized)}}
            >(
                ::core::marker::PhantomData<(*const #s_ident, #(for t in &phantom_ty_idents) { *const #t, })>
            );

            // A `Self::Assoc` in the alias body needs `S: <trait>`. Use the ranked trait at the
            // leaf, which the leaf impl provides for `S = Self`.
            #[allow(dead_code, non_camel_case_types)]
            #[doc(hidden)]
            pub type #fa<
                #(for p in &alias_lts) { #{param_decl(p, DeclBounds::Unsized)}, }
                #(for l in fresh) { #l, }
                #(if s_used) { #s_ident #(if s_maybe_unsized) { : ?::core::marker::Sized } }
                #(for (ix, p) in alias_tycon.iter().enumerate()) {
                    #(if ix > 0 || s_used) {,} #{param_decl(p, DeclBounds::Unsized)}
                }
            >
            #(if alias_needs_bound && (s_used || !alias_method_bounds.is_empty())) {
                where
                    #(if s_used) { #s_ident: #ranked_trait_path_leaf, }
                    #(for w in &alias_method_bounds) { #w, }
            }
            = #unsafety #abi fn(#(#alias_param_tys),*) #alias_out_tokens;

            // `#unsafety #abi` must mirror the trait method: the registered fn's type has to
            // equal the `#fa` alias the floor transmutes to, or the call crosses ABIs.
            #[allow(dead_code, non_snake_case, unused, clippy::too_many_arguments)]
            #[doc(hidden)]
            pub #unsafety #abi fn #re<
                #(for p in &trait_lts) { #{param_decl(p, DeclBounds::Keep)}, }
                #(for p in &m_lts) { #{param_decl(p, DeclBounds::Keep)}, }
                #(for l in fresh) { #l, }
                // `?Sized` only when every `S` here is directly behind `&`/`&mut`: exactly
                // when the original method accepts an unsized `Self`.
                #s_ident #(if s_maybe_unsized) { : ?::core::marker::Sized }
                #(for p in &trait_tycon) {, #{param_decl(p, DeclBounds::Keep)}}
                #(for p in &m_tycon) {, #{param_decl(p, DeclBounds::Keep)}}
            >(
                #(for (pat, ty) in &norm.params), { #pat: #ty }
            ) #out_tokens
            where
                #s_ident: #trait_path_full,
                #(for w in &trait_where) { #w, }
                #(for w in &m_where) { #w, }
            {
                // As in the floor: no `{ ... }` without `unsafe`.
                #(if unsafety.is_some()) { unsafe { #call } }
                #(else) { #call }
            }
        });
    }
    out
}

/// Whether rule 1 may register `impl_`'s own `Self: T`: the impl has no bare-param cyclic bound,
/// and the re-entry fn's `Self: T` is provable from `impl_`'s own bounds.
fn rule1_registration_ok(trait_: &ItemTrait, impl_: &ItemImpl, replacing_table: &Table) -> bool {
    // The impl's trait args (`impl<T> Cast<T> for A` -> `[T]`) are part of the obligation and
    // may not appear in the self type, so the walk must bind them.
    let self_targs = impl_trait_args(impl_);
    !impl_has_bare_param_cyclic_bound(impl_, replacing_table)
        && reachable_side_bounds_ok(
            impl_,
            &impl_.self_ty,
            &trait_.ident,
            &self_targs,
            replacing_table,
        )
}

/// Emits the re-entry registrations (`register::<Mk<...>>(fp, Re::<...> as *const ())`) of
/// `target: trait_<targs>`, one per method. Each is keyed by `fingerprint_expr` with the
/// method's own generics, as the floor looks it up.
///
/// `rt_path` is the path to the `ranked_traits` module from where the statements land.
fn emit_registrations<'a>(
    decycle: &Path,
    rt_path: &TokenStream,
    trait_: &ItemTrait,
    target: &TokenStream,
    target_unsized: bool,
    targs: &[GenericArgument],
    methods: impl IntoIterator<Item = &'a Signature>,
) -> TokenStream {
    let mut out = TokenStream::new();
    for sig in methods {
        let margs = type_const_idents(&sig.generics);
        let fp = fingerprint_expr(
            decycle,
            target,
            target_unsized,
            &trait_.generics,
            targs,
            Some(&sig.generics),
        );
        let mk = reentry_marker_name(&trait_.ident, &sig.ident);
        let re = reentry_fn_name(&trait_.ident, &sig.ident);
        // `as *const ()`, never `as usize`: an integer strips the fn pointer's provenance, and
        // calling the transmuted result is UB. The prologue's `__reentry::scope()` guard handles
        // rollback.
        out.extend(quote! {
            #decycle::__reentry::register::<#rt_path::#mk<#target #(for a in targs) {, #a} #(for i in &margs) {, #i}>>(
                #fp,
                #rt_path::#re::<#target #(for a in targs) {, #a} #(for i in &margs) {, #i}> as *const ()
            );
        });
    }
    out
}

/// Rule 1's registrations for this method's prologue, all on target `Self`: its own
/// instantiation plus each sibling method of `trait_` it can name. They stay inline, not in the
/// shared per-impl fn like rule 2. The same `Re::<Self, ...>` cast emitted twice for one method
/// can hit a rustc region-inference problem with late-bound lifetimes (a spurious `'b: 'a`).
///
/// The final delegating impl of a bare-param impl uses it too. The callers differ only in `rt`,
/// the path to `ranked_traits`: rule 1 runs inside `shadowing_module`, the other outside.
fn build_self_registrations(
    trait_: &ItemTrait,
    impl_: &ItemImpl,
    current_sig: &Signature,
    rt: &TokenStream,
    decycle: &Path,
) -> TokenStream {
    // A generic sibling is registered only when this method's generics can name it. Otherwise
    // nothing in scope instantiates `Mk`/`Re`, and its floor keeps the lookup panic.
    let siblings = trait_fns(trait_).map(|tf| &tf.sig).filter(|sig| {
        sig.ident != current_sig.ident
            && (!method_is_generic(sig) || sibling_method_generics_nameable(current_sig, sig))
    });
    emit_registrations(
        decycle,
        rt,
        trait_,
        &quote!(Self),
        impl_self_may_be_unsized(impl_),
        &impl_trait_args(impl_),
        std::iter::once(current_sig).chain(siblings),
    )
}

/// The bare-param cyclic bounds of `impl_` whose re-entry fns its final impl registers on entry,
/// besides its own `Self: T`: `T: Tr` for `impl<T: Tr> Tr for Box<T>`. The final impl has the real
/// `T: Tr`, which the ranked frames lack, so a run that enters the cycle at `Box<Expr>` finds
/// `Expr`'s re-entry fn at a floor one rank down. Wrapper frames further down register nothing.
///
/// Not under `for<..>`, not for a `?Sized` parameter, and not when an impl of the bound's trait
/// has a self type that may be unsized: the floor folds the layout of its self type only when its
/// impl's self type is sized, and which impl serves `T` is not known here.
fn entry_param_targets(impl_: &ItemImpl, replacing_table: &Table) -> Vec<CyclicBound> {
    if !impl_has_bare_param_cyclic_bound(impl_, replacing_table) {
        return Vec::new();
    }
    let params = crate::names::type_param_idents(&impl_.generics);
    let maybe_unsized = maybe_unsized_type_params(&impl_.generics);
    let heads = cycle_self_heads(replacing_table);
    let mut out: Vec<CyclicBound> = Vec::new();
    for (target, trait_ident, targs, binder) in
        wrapper::cyclic_requirements(impl_, replacing_table, &heads)
    {
        let Type::Path(TypePath { qself: None, path }) = &target else {
            continue;
        };
        let Some(param) = path.get_ident() else {
            continue;
        };
        let Some((_, _, impls)) = replacing_table.get(&trait_ident) else {
            continue;
        };
        if binder
            || !params.contains(param)
            || maybe_unsized.contains(param)
            || impls.iter().any(impl_self_may_be_unsized)
        {
            continue;
        }
        let key = |cb: &CyclicBound| {
            let (target, targs) = (&cb.target, &cb.targs);
            format!(
                "{}|{}|{}",
                cb.trait_ident,
                quote!(#target),
                quote!(#(#targs),*)
            )
        };
        let cb = CyclicBound {
            binder: Vec::new(),
            target: target.clone(),
            trait_ident,
            targs,
        };
        if !out.iter().any(|o| key(o) == key(&cb)) {
            out.push(cb);
        }
    }
    out
}

/// The registrations of `entry_param_targets`, for each method of the final impl's prologue. A
/// generic method of the bound's trait is not registered: nothing here names its generics.
fn entry_param_registrations(
    impl_: &ItemImpl,
    replacing_table: &Table,
    decycle: &Path,
) -> TokenStream {
    let rt = quote!(#{name!("shadowing_module")}::#{name!("ranked_traits")});
    let mut out = TokenStream::new();
    for cb in entry_param_targets(impl_, replacing_table) {
        let Some((trait_, _, _)) = replacing_table.get(&cb.trait_ident) else {
            continue;
        };
        out.extend(emit_registrations(
            decycle,
            &rt,
            trait_,
            &quote!(#{&cb.target}),
            false,
            &cb.targs,
            trait_fns(trait_)
                .map(|tf| &tf.sig)
                .filter(|sig| !method_is_generic(sig)),
        ));
    }
    out
}

/// The targets rule 2 registers for `impl_`, each past its gate. That is every cyclic bound whose
/// side bounds are reachable. For a bound whose ranked chain goes through a wrapper, it is also
/// the wrapper and each type of that chain an impl taken over implements, when `impl_` may name
/// it (`wrapper::registration_ok`).
///
/// A chain through a wrapper reaches floors no other frame registers: the wrapper's own (its
/// frames are bare-param ones, which register nothing) and a member's that `impl_` reaches only
/// through it. Registered in the frame that names the wrapper, they stay live for the whole
/// descent below it. A bound under `for<..>` is planned too: each type of its chain keeps the
/// bound's binder, which the register-once fn declares.
fn rule2_targets(
    impl_: &ItemImpl,
    replacing_table: &Table,
    settled: &wrapper::Settled,
) -> Vec<CyclicBound> {
    let heads = cycle_self_heads(replacing_table);
    let key = |tr: &Ident, ty: &Type, targs: &[GenericArgument]| {
        format!("{}|{}|{}", tr, quote!(#ty), quote!(#(#targs),*))
    };
    let cbs = cyclic_where_bounds(impl_, replacing_table);
    let mut seen: HashSet<String> = cbs
        .iter()
        .map(|cb| key(&cb.trait_ident, &cb.target, &cb.targs))
        .collect();
    let mut out = Vec::new();
    let params = crate::names::type_param_idents(&impl_.generics);
    for cb in cbs {
        let is_wrapper = ranked_target(&cb.target, &heads, &params) == Some(Target::Wrapper);
        let plan = wrapper::Planner::plan(
            replacing_table,
            impl_,
            &cb.target,
            &cb.trait_ident,
            &cb.targs,
        )
        .filter(|p| settled.admits(p));
        let ok = if is_wrapper {
            plan.as_ref()
                .is_some_and(|p| wrapper::registration_ok(impl_, p, 0, replacing_table))
        } else {
            reachable_side_bounds_ok(
                impl_,
                &cb.target,
                &cb.trait_ident,
                &cb.targs,
                replacing_table,
            )
        };
        let binder = cb.binder.clone();
        if ok {
            out.push(cb);
        }
        let Some(plan) = plan else {
            continue;
        };
        for ix in wrapper::reached(&plan) {
            let e = &plan.entries[ix];
            if !matches!(e.kind, wrapper::Kind::Node { .. }) {
                continue;
            }
            if !seen.insert(key(&e.trait_ident, &e.ty, &e.targs)) {
                continue;
            }
            if wrapper::registration_ok(impl_, &plan, ix, replacing_table) {
                out.push(CyclicBound {
                    binder: binder.clone(),
                    target: e.ty.clone(),
                    trait_ident: e.trait_ident.clone(),
                    targs: e.targs.clone(),
                });
            }
        }
    }
    out
}

/// Rule 2's registrations for one impl: `X: T'` at a cross-edge call, gated per
/// `(target, trait)` pair. Another cyclic bound on the same impl may be provable on its own, so
/// the gate is per bound, not per impl. The set does not depend on the method, so it is emitted
/// once per impl into a shared `#[doc(hidden)]` fn that every method's prologue calls. Rule 2
/// targets a type other than `Self`, so hoisting avoids rule 1's same-cast-twice problem.
///
/// Also returns the fresh HRTB binder lifetimes the surviving targets need. The caller declares
/// them on the register-once fn (E0261 otherwise). Each once: the types of a chain planned under
/// `for<..>` share their bound's binder.
///
/// `extra` holds what `coverage` adds: the types further down the cycle this frame can register
/// and some frame reaches unregistered otherwise.
fn build_shared_registrations(
    impl_: &ItemImpl,
    replacing_table: &Table,
    decycle: &Path,
    settled: &wrapper::Settled,
    extra: &[CyclicBound],
) -> (TokenStream, Vec<GenericParam>) {
    let rt = quote!(#{name!("ranked_traits")});
    let mut out = TokenStream::new();
    let mut binders: Vec<GenericParam> = Vec::new();
    // Each target is past its gate. A skipped bound does not declare its binder, so the fn gets
    // no stray param.
    for cb in rule2_targets(impl_, replacing_table, settled)
        .into_iter()
        .chain(extra.iter().cloned())
    {
        let Some((sibling_trait, _, _)) = replacing_table.get(&cb.trait_ident) else {
            continue;
        };
        for lt in &cb.binder {
            if !binders
                .iter()
                .any(|b| quote!(#b).to_string() == quote!(#lt).to_string())
            {
                binders.push(lt.clone());
            }
        }
        let target_unsized =
            bound_target_floor_is_unsized(&cb.target, &cb.trait_ident, &cb.targs, replacing_table);
        // A generic sibling cannot be instantiated here: this fn is shared by every method and
        // has only the impl's generics. `build_cross_edge_generic_registrations` registers it
        // from a method that names them.
        out.extend(emit_registrations(
            decycle,
            &rt,
            sibling_trait,
            &quote!(#{&cb.target}),
            target_unsized,
            &cb.targs,
            trait_fns(sibling_trait)
                .map(|tf| &tf.sig)
                .filter(|sig| !method_is_generic(sig)),
        ));
    }
    (out, binders)
}

/// Rule 2 for the generic methods `build_shared_registrations` leaves out.
///
/// Same bounds, gate and fingerprint; only the place differs. A generic method's registration
/// must name the callee's method type arguments, and only the body of the descending method has
/// any. So it goes inline in each method's prologue, like rule 1.
/// `sibling_method_generics_nameable` decides which siblings that scope can spell; the rest keep
/// the lookup panic. This matters at `recurse_level = 1`, where the callee's own inductive frame
/// never runs to register the method.
///
/// An HRTB-bound target (`for<'a> B<'a>: Cb`) is skipped: only the register-once fn can declare
/// its binder lifetimes.
fn build_cross_edge_generic_registrations(
    impl_: &ItemImpl,
    replacing_table: &Table,
    current_sig: &Signature,
    decycle: &Path,
    settled: &wrapper::Settled,
    extra: &[CyclicBound],
) -> TokenStream {
    let mut out = TokenStream::new();
    if !method_is_generic(current_sig) {
        return out; // nothing in scope names a callee's method generics
    }
    let rt = quote!(#{name!("ranked_traits")});
    for cb in rule2_targets(impl_, replacing_table, settled)
        .into_iter()
        .chain(extra.iter().cloned())
    {
        let Some((sibling_trait, _, _)) = replacing_table.get(&cb.trait_ident) else {
            continue;
        };
        if !cb.binder.is_empty() {
            continue;
        }
        let target_unsized =
            bound_target_floor_is_unsized(&cb.target, &cb.trait_ident, &cb.targs, replacing_table);
        out.extend(emit_registrations(
            decycle,
            &rt,
            sibling_trait,
            &quote!(#{&cb.target}),
            target_unsized,
            &cb.targs,
            trait_fns(sibling_trait).map(|tf| &tf.sig).filter(|sig| {
                method_is_generic(sig) && sibling_method_generics_nameable(current_sig, sig)
            }),
        ));
    }
    out
}

/// `item, item, ..` (a trailing comma allowed) up to the end of `input`.
fn parse_comma_separated<T>(
    input: ParseStream,
    item: fn(ParseStream) -> Result<T>,
) -> Result<Vec<T>> {
    let mut items = Vec::new();
    while !input.is_empty() {
        items.push(item(input)?);
        if !input.is_empty() {
            input.parse::<Token![,]>()?;
        }
    }
    Ok(items)
}

/// `(a, b)`.
fn parse_pair<A: Parse, B: Parse>(input: ParseStream) -> Result<(A, B)> {
    let content;
    parenthesized!(content in input);
    let a = content.parse()?;
    content.parse::<Token![,]>()?;
    Ok((a, content.parse()?))
}

/// The ident of a `#[decycle]` trait's ranked twin (`<Trait>Ranked<suffix>`), given the trait's
/// own ident before any renames. Semver-committed.
#[cfg(test)]
fn ranked_trait_name(trait_ident: &Ident) -> Ident {
    name!("{}Ranked", trait_ident)
}

/// The name of the private module decycle nests every cycle's ranked-trait machinery under.
#[cfg(test)]
fn shadowing_module_name() -> Ident {
    name!("shadowing_module")
}

/// The module inside `shadowing_module` that holds the ranked traits.
#[cfg(test)]
fn ranked_traits_module_name() -> Ident {
    name!("ranked_traits")
}

/// The path to a trait's ranked twin, as seen from where `finalize` emits its output.
/// Semver-committed.
#[cfg(test)]
fn ranked_trait_path(trait_ident: &Ident) -> Path {
    let shadowing = shadowing_module_name();
    let ranked_mod = ranked_traits_module_name();
    let ranked = ranked_trait_name(trait_ident);
    parse_quote!(#shadowing::#ranked_mod::#ranked)
}

/// Where the rank parameter goes in a `#[decycle]` trait's generics: before the first non-lifetime
/// generic, or at the end if there is none.
fn ranked_trait_rank_loc(trait_: &ItemTrait) -> usize {
    trait_
        .generics
        .params
        .iter()
        .position(|param| !matches!(param, GenericParam::Lifetime(_)))
        .unwrap_or(trait_.generics.params.len())
}

/// The marker type minted per (trait, method), `__Mk_<Trait>_<method><suffix>`: the registry key.
fn reentry_marker_name(trait_ident: &Ident, method_ident: &Ident) -> Ident {
    name!("__Mk_{}_{}", trait_ident, method_ident)
}

/// The re-entry fn (`__Re_<Trait>_<method><suffix>`) whose address a registration stores.
fn reentry_fn_name(trait_ident: &Ident, method_ident: &Ident) -> Ident {
    name!("__Re_{}_{}", trait_ident, method_ident)
}

/// A caller-supplied ranking rule for an indirect or projection cross-edge that the plain scan
/// cannot rank.
///
/// `normalize` rewrites a projection target (`<G as EmptyGroup>::Fill<S>`) to its concrete form
/// (`Group<S, O, C>`) before ranking, so it acts like an ordinary member bound. `foreign_impls`
/// are the in-module impls of that concrete type. They join the ranked set and get a full ranked
/// chain.
///
/// `foreign_impls` must not contain a rank-preserving transparent wrapper
/// (`impl<R, Slot: XRanked<R>> XRanked<R> for Group<Slot>`). Emit that yourself.
pub struct AlsoRank {
    pub normalize: Vec<(Type, Type)>,
    pub foreign_impls: Vec<ItemImpl>,
}

impl Parse for AlsoRank {
    fn parse(input: ParseStream) -> Result<Self> {
        let content;
        braced!(content in input);

        // normalize: [ (From, To), (From, To), ... ]
        let norm_content;
        bracketed!(norm_content in content);
        let normalize = parse_comma_separated(&norm_content, parse_pair)?;

        // foreign_impls: { impl ... for ... {}, impl ... }
        let impls_content;
        braced!(impls_content in content);
        let foreign_impls = parse_comma_separated(&impls_content, ItemImpl::parse)?;

        Ok(AlsoRank {
            normalize,
            foreign_impls,
        })
    }
}

impl template_quote::ToTokens for AlsoRank {
    fn to_tokens(&self, tokens: &mut TokenStream) {
        let foreign_impls = &self.foreign_impls;
        tokens.extend(quote! {
            {
                [ #(for (from, to) in &self.normalize) { (#from, #to), } ]
                { #(#foreign_impls),* }
            }
        });
    }
}

/// The full input to `finalize`: a `#[decycle]` module's traits and impls plus the settings.
/// Build it to run the ranked transformation without the attribute. Semver-committed.
pub struct FinalizeArgs {
    /// Paths of the `#[decycle]`-annotated traits participating in the cycle.
    pub working_list: Vec<Path>,
    /// The `#[decycle]` trait definitions in the module.
    pub traits: Vec<ItemTrait>,
    /// The module's trait impls (the cyclic ones get rewritten).
    pub contents: Vec<ItemImpl>,
    /// Compile-time expansion depth (at least 1).
    pub recurse_level: usize,
    /// `true` emits the runtime re-entry registry for unbounded depth; `false` stops at a
    /// fixed-depth floor.
    pub support_infinite_cycle: bool,
    /// `(original_ident, local_alias)` pairs from this module's own `#[decycle] use path::T as R;`.
    pub renames: Vec<(Ident, Ident)>,
    /// Caller-supplied ranking rules for indirect or projection cross-edges. Empty changes nothing.
    pub also_rank: Vec<AlsoRank>,
    /// Explicit path to the decycle crate. `None` recovers it from `working_list`, as the
    /// attribute does. A programmatic caller sets `Some(p)`.
    pub decycle_path: Option<Path>,
}

impl Parse for FinalizeArgs {
    /// The wire form `__finalize!` receives: an announce trampoline input
    /// `@announce_format "2" [decycle::__finalize!] ENTRY* REST` (the prefix is the version of
    /// announce's wire format: optional here, and a different version is an error). Each ENTRY is
    /// one foreign `#[decycle]` trait, newest first; REST is decycle's own header
    /// `"decycle" "VERSION" { traits, } { impls, } LEVEL BOOL [renames] {also_rank}?`.
    fn parse(input: ParseStream) -> Result<Self> {
        let announce_input: announce::format::Input = input.parse()?;
        let working_list: Vec<Path> = announce_input.list.0.iter().map(|c| c.path()).collect();
        let rest = announce_input.rest;
        let mut args = syn::parse::Parser::parse2(parse_rest, rest)?;
        // Newest first, ahead of the module's own traits. Read after REST, whose `renames` name a
        // stand-in's local alias.
        let mut traits: Vec<ItemTrait> = announce_input
            .entries
            .iter()
            .map(|entry| receive_carried_trait(entry, &args.renames))
            .collect();
        traits.append(&mut args.traits);
        args.traits = traits;
        args.working_list = working_list;
        Ok(args)
    }
}

fn parse_rest(input: ParseStream) -> Result<FinalizeArgs> {
    let _crate_identity: LitStr = input.parse()?;
    let crate_version: LitStr = input.parse()?;
    let expected_version = env!("CARGO_PKG_VERSION");
    if crate_version.value() != expected_version {
        abort!(
            Span::call_site(),
            "version mismatch: expected '{}', got '{}'",
            expected_version,
            crate_version.value()
        )
    }

    let traits_content;
    braced!(traits_content in input);
    let traits = parse_comma_separated(&traits_content, ItemTrait::parse)?;

    let contents_content;
    braced!(contents_content in input);
    let contents = parse_comma_separated(&contents_content, ItemImpl::parse)?;

    let lit: LitInt = input.parse()?;
    let recurse_level = lit.base10_parse()?;

    let support_infinite_cycle = if input.is_empty() {
        false
    } else {
        let lit: LitBool = input.parse()?;
        lit.value
    };

    // One `(original, local)` pair per `#[decycle] use original::path::T as R;`. A carried trait
    // keeps its original ident, while local impls and bounds spell it `R`.
    let renames = if input.is_empty() {
        Vec::new()
    } else {
        let renames_content;
        bracketed!(renames_content in input);
        parse_comma_separated(&renames_content, parse_pair)?
    };

    // The `also_rank` group, absent when empty.
    let also_rank = if input.is_empty() {
        Vec::new()
    } else {
        let content;
        braced!(content in input);
        parse_comma_separated(&content, AlsoRank::parse)?
    };

    Ok(FinalizeArgs {
        working_list: Vec::new(),
        traits,
        contents,
        recurse_level,
        support_infinite_cycle,
        renames,
        also_rank,
        // The wire form does not carry this; only a programmatic caller sets it.
        decycle_path: None,
    })
}

impl FinalizeArgs {
    /// The continuation list the trampoline walks: every `#[decycle] use`d trait's announce macro,
    /// then `__finalize` (`working_list`, each as `path!`).
    pub fn cont_list(&self) -> announce::format::ContList {
        self.working_list
            .iter()
            .cloned()
            .map(announce::format::Cont::bang)
            .collect()
    }

    /// Decycle's own header: the REST of the trampoline input, which announce never touches.
    pub fn rest_tokens(&self) -> TokenStream {
        let crate_identity = LitStr::new(&crate::get_crate_identity(), Span::call_site());
        let crate_version = env!("CARGO_PKG_VERSION");
        let traits = &self.traits;
        let contents = &self.contents;

        let recurse_level = &self.recurse_level;
        let support_infinite_cycle = &self.support_infinite_cycle;
        let also_rank = &self.also_rank;

        quote! {
            #crate_identity
            #crate_version
            { #(#traits),* }
            { #(#contents),* }
            #recurse_level
            #support_infinite_cycle
            [ #(for (original, local) in &self.renames), { (#original, #local) } ]
            #(if !also_rank.is_empty()) {
                { #(#also_rank),* }
            }
        }
    }
}

impl template_quote::ToTokens for FinalizeArgs {
    /// `[list] REST` — a trampoline input with no entries yet.
    fn to_tokens(&self, tokens: &mut TokenStream) {
        let list = self.cont_list();
        let rest = self.rest_tokens();
        tokens.extend(quote! { #list #rest });
    }
}

/// The rank at the floor: `()`, on every leaf impl (`impl … XxxRanked<()> for T`).
/// Semver-committed.
fn floor_rank() -> Type {
    parse_quote!(())
}

/// The ident of the decoy rank, an uninhabited `pub enum Decoy<suffix> {}` declared in
/// `ranked_traits` beside the ranked traits.
fn decoy_rank_name() -> Ident {
    name!("Decoy")
}

/// The decoy rank, spelled from inside `ranked_traits`. Every floor impl
/// (`impl XxxRanked<()> for T`) gets a twin at this rank with the same `#[cfg]`s, generics,
/// where-clause and associated items, and `unreachable!` method bodies.
///
/// The twin keeps the floor from being chosen by elimination. When nothing pins a call's rank,
/// inference picks it: `self.base()` in an impl of another trait with no `Self: Base` bound, or
/// `(B, crate::other::Leaf).step(..)` through a pair impl whose `Leaf` has no ranked impl. If
/// the step impl (`XxxRanked<(R,)>`) is ruled out, the floor would be the only impl left. The
/// call would compile against it and fail at run time, since no frame registered anything for
/// it. With the twin, two impls are left, and every solver reports `E0283` at the call.
///
/// A pinned rank (by a where-bound, a supertrait, or decycle's own `Self: XxxRanked<..>` bounds)
/// is unaffected: no rank decycle spells unifies with the decoy, and nothing outside the
/// generated module names it. A ranked supertrait holds at the decoy through its own twin.
fn decoy_rank() -> Type {
    let decoy = decoy_rank_name();
    parse_quote!(#decoy)
}

/// One rank step: `rank_succ(&R) = (R,)`. Compose it to spell concrete ranks the same way decycle
/// does. Semver-committed.
fn rank_succ(rank: &Type) -> Type {
    parse_quote!((#rank,))
}

/// The rank the final delegating impls enter at: `rank_succ` applied `recurse_level` times to
/// `()`. So `initial_rank(0) = ()`, `initial_rank(1) = ((),)`, and so on. Semver-committed.
fn initial_rank(recurse_level: usize) -> Type {
    (0..recurse_level).fold(floor_rank(), |rank, _| rank_succ(&rank))
}

/// Drops each plain trait bound (`T: Tr`, not `?Sized`) that `keep(bounded type, trait path)`
/// rejects, in the type params and in the where-clause. A where-predicate left with no bound is
/// dropped; a param left with none loses its colon.
fn retain_trait_bounds(generics: &mut Generics, mut keep: impl FnMut(&Type, &Path) -> bool) {
    let mut keep_bound = |ty: &Type, bound: &TypeParamBound| match bound {
        TypeParamBound::Trait(TraitBound {
            modifier: TraitBoundModifier::None,
            path,
            ..
        }) => keep(ty, path),
        _ => true,
    };
    for tp in generics.type_params_mut() {
        let ty = Type::Path(TypePath {
            qself: None,
            path: tp.ident.clone().into(),
        });
        tp.bounds = std::mem::take(&mut tp.bounds)
            .into_iter()
            .filter(|b| keep_bound(&ty, b))
            .collect();
        if tp.bounds.is_empty() {
            tp.colon_token = None;
        }
    }
    let mut where_clause = WhereClause {
        where_token: Default::default(),
        predicates: Punctuated::new(),
    };
    for pred in generics
        .where_clause
        .take()
        .into_iter()
        .flat_map(|wc| wc.predicates)
    {
        match pred {
            WherePredicate::Type(mut pt) => {
                pt.bounds = std::mem::take(&mut pt.bounds)
                    .into_iter()
                    .filter(|b| keep_bound(&pt.bounded_ty, b))
                    .collect();
                if !pt.bounds.is_empty() {
                    where_clause.predicates.push(WherePredicate::Type(pt));
                }
            }
            other => where_clause.predicates.push(other),
        }
    }
    generics.where_clause = (!where_clause.predicates.is_empty()).then_some(where_clause);
}

fn is_self_type(ty: &Type) -> bool {
    matches!(ty, Type::Path(TypePath { qself: None, path }) if path.is_ident("Self"))
}

/// The entries of `replacing_table` in trait declaration order (`traits`). Every loop that emits
/// tokens or picks which error to report uses this, not the `HashMap`, whose order is random per
/// process. Otherwise the expansion would differ between compilations, which breaks reproducible
/// builds and incremental compilation.
fn in_declaration_order<'a>(
    traits: &[ItemTrait],
    replacing_table: &'a Table,
) -> Vec<&'a (ItemTrait, usize, Vec<ItemImpl>)> {
    let mut seen = HashSet::new();
    traits
        .iter()
        .filter(|trait_| seen.insert(trait_.ident.clone()))
        .filter_map(|trait_| replacing_table.get(&trait_.ident))
        .collect()
}

/// Rejects `type Assoc = Self;` (or any type containing `Self`) when the trait's associated type
/// has a bound on a `#[decycle]` trait. The ranked trait's bound refers to the original trait, so
/// this makes a cycle through the final impl.
fn check_assoc_type_self(in_order: &[&(ItemTrait, usize, Vec<ItemImpl>)]) {
    let decycle_idents: HashSet<&Ident> = in_order
        .iter()
        .map(|(trait_, _, _)| &trait_.ident)
        .collect();

    for (trait_, _, impls) in in_order.iter().copied() {
        for trait_item in &trait_.items {
            let TraitItem::Type(TraitItemType {
                ident: assoc_ident,
                bounds,
                ..
            }) = trait_item
            else {
                continue;
            };

            // Single-segment match only: `some::mod::Foo` is a different item.
            let has_decycle_bound = bounds.iter().any(|bound| {
                if let TypeParamBound::Trait(TraitBound { path, .. }) = bound {
                    if path.leading_colon.is_none() && path.segments.len() == 1 {
                        return decycle_idents.contains(&path.segments[0].ident);
                    }
                }
                false
            });

            if !has_decycle_bound {
                continue;
            }

            // `Self` anywhere in the type (`Box<Self>`, `(Self,)`) makes the same cycle.
            for impl_ in impls {
                for impl_item in &impl_.items {
                    let ImplItem::Type(ImplItemType { ident, ty, .. }) = impl_item else {
                        continue;
                    };
                    if ident != assoc_ident {
                        continue;
                    }
                    if type_has(ty, &is_self_type) {
                        abort!(
                            ty,
                            "infinite recursive definition: `type {} = ...` referencing `Self` with #[decycle] trait bound",
                            assoc_ident;
                            help = assoc_ident.span() =>
                            "associated type `{}` has a bound on a #[decycle] trait, \
                             and this assignment references `Self`, creating a cycle in the ranking mechanism",
                            assoc_ident
                        );
                    }
                }
            }
        }
    }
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
fn check_no_defaulted_trait_generics(trait_: &ItemTrait) {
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
/// These are the ranked engine's rules, the stricter set. Use `check_trait_structural` for a
/// trait meant for `#[decycle(structural)]` only.
///
/// Behind `decycle::check`, which an announced trait lists among the options of `#[announce]`.
pub fn check_trait(trait_: &ItemTrait) {
    check_no_defaulted_trait_generics(trait_);
    check_no_impl_trait_output_in(trait_);
}

/// `check_trait` for a trait used with `#[decycle(structural)]`: only the rules both engines share
/// (no `async fn`, no return-position `impl Trait`). Param defaults are allowed: the structural
/// engine adds no rank argument.
///
/// Behind `decycle::check(structural)`.
pub fn check_trait_structural(trait_: &ItemTrait) {
    check_no_impl_trait_output_in(trait_);
}

/// The supertraits of the ranked twin. A supertrait that is a trait of this batch, named bare (or
/// `self::`), becomes its ranked twin at the same `Rank` (`trait EvalRanked<Rank>:
/// BaseRanked<Rank>`). Other supertraits stay as written.
///
/// Left as written, `X: EvalRanked<Rank>` would imply only `X: Base`. A body inside
/// `shadowing_module` cannot use that: there the bare `Base` is the empty dummy, so `x.base()`
/// resolves only through `BaseRanked<_>`, at a rank no bound pins (E0275/E0283). Ranked, the
/// supertrait carries the rank down: `X: EvalRanked<Rank>` implies `X: BaseRanked<Rank>`. The
/// leaf `EvalRanked<()>` needs `BaseRanked<()>`, which `Base`'s leaf gives for the same self type.
fn ranked_supertraits(
    trait_: &ItemTrait,
    replacing_table: &Table,
) -> Punctuated<TypeParamBound, Token![+]> {
    let replacer = TraitReplacer::new(
        replacing_table,
        &TokenStream::new(),
        parse_quote!(#{name!("Rank")}),
    );
    let mut supertraits = trait_.supertraits.clone();
    for bound in supertraits.iter_mut() {
        if let TypeParamBound::Trait(TraitBound { path, .. }) = bound {
            if ranked_supertrait(path, trait_, replacing_table).is_some() {
                replacer.try_replace_path(path);
            }
        }
    }
    supertraits
}

/// The batch trait a supertrait bound of `trait_` names, when `ranked_supertraits` ranks it: it is
/// named bare (or `self::`) and implemented here for the self type of every impl of `trait_`. Its
/// ranked twin exists only for those. A supertrait implemented elsewhere stays the real trait.
fn ranked_supertrait(path: &Path, trait_: &ItemTrait, replacing_table: &Table) -> Option<Ident> {
    let mut probe = path.clone();
    crate::names::strip_leading_self(&mut probe);
    if probe.leading_colon.is_some() || probe.segments.len() != 1 {
        return None;
    }
    let sup = &probe.segments[0].ident;
    let (_, _, sup_impls) = replacing_table.get(sup)?;
    let own_impls = replacing_table
        .get(&trait_.ident)
        .map_or(&[][..], |(_, _, impls)| &impls[..]);
    let implemented_here = own_impls.iter().all(|im| {
        sup_impls.iter().any(|cand| {
            let vars = crate::names::type_param_idents(&cand.generics);
            crate::unify::unify_type(&vars, &cand.self_ty, &im.self_ty).is_some()
        })
    });
    implemented_here.then(|| sup.clone())
}

/// The re-entry registrations of `impl_`'s supertraits, for `Self`, in its inductive frame.
///
/// A ranked supertrait lets this frame's body call a supertrait method (`self.base()`) at the
/// frame's rank. That may enter the supertrait's chain one step above its floor, where the floor
/// looks up the supertrait's re-entry fn. Rule 2 registers a written cyclic bound `X: Base`; the
/// supertrait is such an edge on `Self`, only implied. So it is registered here like rule 1:
/// every non-generic method of every supertrait the ranked twin reaches, for `Self`.
fn build_supertrait_registrations(
    trait_: &ItemTrait,
    impl_: &ItemImpl,
    replacing_table: &Table,
    decycle: &Path,
) -> TokenStream {
    let mut out = TokenStream::new();
    let rt = quote!(#{name!("ranked_traits")});
    let self_unsized = impl_self_may_be_unsized(impl_);
    for sup in supertrait_targets(trait_, impl_, replacing_table) {
        if !sup.ok {
            continue;
        }
        let (sup_trait, _, _) = &replacing_table[&sup.trait_ident];
        out.extend(emit_registrations(
            decycle,
            &rt,
            sup_trait,
            &quote!(Self),
            self_unsized,
            &sup.targs,
            trait_fns(sup_trait)
                .map(|tf| &tf.sig)
                .filter(|sig| !method_is_generic(sig)),
        ));
    }
    out
}

/// A ranked supertrait `impl_`'s frame may call, for `Self`, and whether it may register its
/// re-entry fn (`ok`).
struct SuperTarget {
    trait_ident: Ident,
    targs: Vec<GenericArgument>,
    ok: bool,
}

/// Every ranked supertrait `impl_`'s frame reaches, transitively. Rule 1's conditions decide
/// `ok`. One whose arguments name the trait's own params is left out: it cannot be named for
/// `Self`. So is every one of an impl with a bare-param cyclic bound.
fn supertrait_targets(
    trait_: &ItemTrait,
    impl_: &ItemImpl,
    replacing_table: &Table,
) -> Vec<SuperTarget> {
    let mut out = Vec::new();
    if impl_has_bare_param_cyclic_bound(impl_, replacing_table) {
        return out;
    }
    let mut seen: HashSet<Ident> = Default::default();
    let mut queue: Vec<&ItemTrait> = vec![trait_];
    while let Some(sub) = queue.pop() {
        let sub_params: HashSet<String> = type_const_idents(&sub.generics)
            .iter()
            .map(Ident::to_string)
            .collect();
        for bound in &sub.supertraits {
            let TypeParamBound::Trait(TraitBound { path, .. }) = bound else {
                continue;
            };
            let Some(sup) = ranked_supertrait(path, sub, replacing_table) else {
                continue;
            };
            if !seen.insert(sup.clone()) {
                continue;
            }
            let (sup_trait, _, _) = &replacing_table[&sup];
            queue.push(sup_trait);
            let targs = nonlifetime_path_args(&path.segments.last().unwrap().arguments);
            let names_sub_param = targs.iter().any(|a| {
                quote!(#a)
                    .to_string()
                    .split_whitespace()
                    .any(|t| sub_params.contains(t))
            });
            if names_sub_param {
                continue;
            }
            let ok = reachable_side_bounds_ok(impl_, &impl_.self_ty, &sup, &targs, replacing_table);
            out.push(SuperTarget {
                trait_ident: sup,
                targs,
                ok,
            });
        }
    }
    out
}

/// Runs the ranked `#[decycle]` expansion and returns the rewritten module tokens.
///
/// The lowest-level programmatic entry point. Build a `FinalizeArgs` for the module's
/// `#[decycle]` traits and impls, optionally with `AlsoRank` rules for cross-edges the plain scan
/// cannot rank. The `#[decycle]` attribute ends up here; call it directly only when building
/// macro tooling on decycle. Stable and semver-committed.
pub fn finalize(args: FinalizeArgs) -> TokenStream {
    // Apply this module's renames (`#[decycle] use path::T as R;`) before indexing traits by
    // ident. A carried trait keeps its original name `T`, but local impls and bounds spell it
    // `R`; matching on `T` would drop every local impl of `R`.
    //
    // A trait received from a trampoline is already renamed by the entry that carried it
    // (`receive_carried_trait`). A second, by-name pass could rename the wrong trait: a local
    // `trait Walk` beside `#[decycle] use d::Walk as W`, or the carried `Y` of
    // `use d::X as Y; use d::Y as Z`. So skip a pair whose alias a carried trait already bears,
    // and rename only the caller's own traits.
    let mut traits = args.traits.clone();
    for (original, local) in &args.renames {
        let applied = traits.iter().any(|t| is_carried(t) && &t.ident == local);
        if applied {
            continue;
        }
        if let Some(t) = traits
            .iter_mut()
            .find(|t| &t.ident == original && !is_carried(t))
        {
            t.ident = local.clone();
        }
    }

    // Rewrite projection targets by the normalize rules before indexing, so
    // `<G as EmptyGroup>::Fill<Substruct>` reads as the concrete `Group<Substruct,O,C>` everywhere
    // downstream.
    let normalize_rules: Vec<(Type, Type)> = args
        .also_rank
        .iter()
        .flat_map(|ar| ar.normalize.iter().cloned())
        .collect();
    let mut contents = args.contents.clone();
    for impl_ in &mut contents {
        // `process_module` has done this already; a direct caller may not have.
        crate::names::ungroup_impl_header(impl_);
        normalize_obligation_targets(impl_, &normalize_rules);
    }

    let mut replacing_table: Table = traits
        .iter()
        .map(|trait_| {
            let loc = ranked_trait_rank_loc(trait_);
            let impls = contents
                .iter()
                .filter(|item_impl| {
                    item_impl
                        .trait_
                        .as_ref()
                        .and_then(|p| p.1.segments.last())
                        .is_some_and(|seg| seg.ident == trait_.ident)
                })
                .cloned()
                .collect::<Vec<_>>();
            if impls.is_empty() {
                emit_warning!(
                    &trait_.ident,
                    "trait '{}' has no implementations",
                    &trait_.ident
                );
            }
            (trait_.ident.clone(), (trait_.clone(), loc, impls))
        })
        .collect();

    check_assoc_type_self(&in_declaration_order(&traits, &replacing_table));
    for (trait_, _, _) in in_declaration_order(&traits, &replacing_table) {
        check_no_defaulted_trait_generics(trait_);
    }

    // Add each `also_rank` foreign impl (`impl __UnparseDyn for Group<Substruct,O,C>`) to its
    // trait's ranked set, so it gets a full ranked chain and `reachable_side_bounds_ok` can match
    // it. Only concrete member-shaped impls: ranking a rank-preserving `∀Slot` wrapper would mint
    // a separate floor that hits the bare-param skip.
    for ar in &args.also_rank {
        for impl_ in &ar.foreign_impls {
            let mut impl_ = impl_.clone();
            crate::names::ungroup_impl_header(&mut impl_);
            normalize_obligation_targets(&mut impl_, &normalize_rules);
            let Some(seg) = impl_.trait_.as_ref().and_then(|t| t.1.segments.last()) else {
                abort!(
                    impl_,
                    "decycle also_rank: a foreign impl must be a trait impl"
                );
            };
            let seg_ident = seg.ident.clone();
            match replacing_table.get_mut(&seg_ident) {
                Some(entry) => entry.2.push(impl_),
                None => abort!(
                    seg_ident,
                    "decycle also_rank: foreign impl targets unknown #[decycle] trait `{}`",
                    seg_ident
                ),
            }
        }
    }

    // Calls through a wrapper with parts outside the cycle: plan each edge's ranked chain, decide
    // the bridges, and drop each wrapper bound `peel` kept whose chain cannot be ranked.
    let settled = wrapper::settle(&traits, &mut replacing_table);

    // A renamed trait's original name (`#[decycle] use super::T as R;`) still reaches
    // `shadowing_module` through `use super::super::*;`. A bare cross-edge call in the inductive
    // body would then see both the ranked trait (via `R`) and `T` (E0034). So shadow each
    // original name too, once, skipping names already shadowed.
    let mut dummied: HashSet<String> = replacing_table.keys().map(|i| i.to_string()).collect();
    let renamed_original_dummies: Vec<Ident> = args
        .renames
        .iter()
        .filter(|(original, local)| original != local && dummied.insert(original.to_string()))
        .map(|(original, _)| original.clone())
        .collect();

    // The decycle crate path: `args.decycle_path` if set, else from the working list.
    // `process_module` always appends `#decycle::__finalize` last, and the trampoline only drops
    // the head, so dropping the last segment gives the caller's `decycle = path`.
    let decycle_path: Path = args.decycle_path.clone().unwrap_or_else(|| {
        let last: Path = args
            .working_list
            .last()
            .cloned()
            .unwrap_or_else(|| parse_quote!(::decycle::__finalize));
        let n = last.segments.len();
        Path {
            leading_colon: last.leading_colon,
            segments: last
                .segments
                .into_iter()
                .take(n.saturating_sub(1))
                .collect(),
        }
    });

    // Decide what each frame registers besides its own rules, and report each call through which
    // a run past the floor would still find no re-entry fn. Without `support_infinite_cycle` the
    // floor panics by design.
    let coverage = if args.support_infinite_cycle {
        coverage::analyze(
            &in_declaration_order(&traits, &replacing_table),
            &replacing_table,
            &settled,
            args.recurse_level,
        )
    } else {
        coverage::Coverage::default()
    };

    let initial_rank = initial_rank(args.recurse_level);
    // What the floor's methods do; its decoy twin's are `LeafBody::Decoy` either way.
    let floor_body = if args.support_infinite_cycle {
        LeafBody::Reentry
    } else {
        LeafBody::Limit
    };

    // Every loop below that emits tokens uses `in_order`, never the `HashMap`.
    let in_order = in_declaration_order(&traits, &replacing_table);

    let rt_prefix = quote!(#{name!("ranked_traits")}::);

    quote! {
        // Keeps method calls on the ranked traits apart from calls on the original traits.
        #[doc(hidden)]
        mod #{name!("shadowing_module")} {

            // `pub` avoids "private associated type `MyTraitRanked::AssocTy` in public
            // interface" when delegating MyTrait.
            pub mod #{name!("ranked_traits")} {

                // for ImplSelfTy
                #[allow(unused)]
                use super::super::*;

                // The rank of each floor's twin (see `decoy_rank`).
                #[allow(unused)]
                #[doc(hidden)]
                pub enum #{decoy_rank_name()} {}

                #(for (trait_, rank_loc, impls) in in_order.iter().copied()) {

                    // pub trait MyTraitRanked<'a, Rank, T>
                    //
                    // A declaration, so use `param_decl(_, Keep)`: it keeps a `const N: usize`
                    // param's kind and bounds and strips only defaults. `.ty_generics()` gives
                    // the reference form `N`, which would redeclare `N` as a type (E0747).
                    #(let ranked_generics = trait_.generics.insert(*rank_loc, parse_quote!(#{name!("Rank")}))) {
                    #[allow(unused)]
                    #[doc(hidden)]
                    pub trait #{name!("{}Ranked", &trait_.ident)}
                    #(if !ranked_generics.params.is_empty()) {
                        < #(for p in &ranked_generics.params), { #{param_decl(p, DeclBounds::Keep)} } >
                    }
                    #{trait_.colon_token} #{ranked_supertraits(trait_, &replacing_table)} {
                        #(for item in &trait_.items) { #{process_trait_item_for_ranked(item)} }
                    }
                    }

                    // Per trait × method: type_name key marker, explicit fn-pointer alias,
                    // and the full-height re-entry fn (unbounded mode only).
                    #(if args.support_infinite_cycle) {
                        #{emit_reentry_items(trait_, *rank_loc)}
                    }

                    #(for (impl_ix, impl_) in impls.iter().enumerate()) {

                        #(let g = wrapper::floor_generics(
                            impl_,
                            &replacing_table,
                            settled.ranked_floor(&trait_.ident, impl_ix),
                        )) {
                            // Leaf: impl<'a, T> MyTraitRanked<'a, (), T> for ImplSelfTy
                            // Emitted twice: the floor at `()`, then its decoy twin, identical but
                            // for the rank and the method bodies. Copy the impl's `#[cfg]`s so a
                            // cfg-gated leaf goes away with its self type (E0412). `unused_mut`:
                            // the floor only forwards or diverges, so a `mut` param is unused.
                            #(for (rank, body) in [
                                (floor_rank(), floor_body),
                                (decoy_rank(), LeafBody::Decoy),
                            ]) {
                                #(for a in &crate::extract_cfg_attrs(&impl_.attrs)) { #a }
                                #[allow(unused_variables, unused_mut)]
                                impl #{g.impl_generics()}
                                #{name!("{}Ranked", &trait_.ident)}
                                #{impl_.trait_.as_ref().unwrap().1.segments.last().unwrap().arguments.insert(*rank_loc, rank)}
                                for #{&impl_.self_ty} #{&g.where_clause} {
                                    #{emit_impl_items_leaf(impl_, trait_, body, &decycle_path)}
                                }
                            }
                        }

                    }

                    // Bridges: the types outside the cycle that a wrapper's ranked chain reaches
                    // (`wrapper::emit_bridge`). Generic over the rank, the decoy's included.
                    #(for b in settled.bridges.iter().filter(|b| b.trait_ident == trait_.ident)) {
                        #{wrapper::emit_bridge(trait_, *rank_loc, b)}
                    }
                }
            }

            #[allow(unused)]
            use super::*;

            // Shadow each cycle trait's name with an empty dummy trait. A local item beats a
            // glob import, so calls in the inductive body cannot resolve to the final impls,
            // which would reset the rank to InitialRank.
            #(for (trait_, _, _) in in_order.iter().copied()) {
                #[allow(non_camel_case_types)]
                trait #{&trait_.ident} {}
            }

            // Also shadow a renamed trait's original name, which arrives through
            // `use super::super::*;`.
            #(for original in &renamed_original_dummies) {
                #[allow(non_camel_case_types)]
                trait #original {}
            }

            // Bring ranked traits into scope so method calls resolve to ranked versions
            // via where clause bounds.
            #[allow(unused)]
            use #{name!("ranked_traits")}::*;

            #(for (trait_, rank_loc, impls) in in_order.iter().copied()) {
                #(for (impl_ix, impl_) in impls.iter().enumerate()) {

                    #[allow(unused)]
                    use super::super::*;

                    // Inductive step: the user's impl with trait paths ranked. The trait path
                    // gets rank `(Rank,)`; the body and where-clause get `Rank`.
                    #{
                        use syn::visit_mut::VisitMut;

                        let mut modified_impl = impl_.clone();
                        // `XxxRanked` is a safe trait even when the user's trait is `unsafe`
                        // (E0199 otherwise). Only the final impl keeps `unsafe`.
                        modified_impl.unsafety = None;

                        // Protect kept foreign-target premises before the rank rewrite.
                        requalify_foreign_premises(&mut modified_impl.generics, &replacing_table);

                        let rank: Type = parse_quote!(#{name!("Rank")});
                        TraitReplacer::new(&replacing_table, &rt_prefix, parse_quote!((#rank,)))
                            .visit_path_mut(&mut modified_impl.trait_.as_mut().unwrap().1);

                        TraitReplacer::new(&replacing_table, &rt_prefix, rank)
                            .keep_premise_calls(impl_, &replacing_table)
                            .visit_item_impl_mut(&mut modified_impl);

                        // Desugar input-position `impl Trait` after the ranking passes, so its
                        // bound stays on the public trait. Qualify it with `super::` first: the
                        // bare name here is the empty dummy. This runs before the registrations
                        // below, which key on each method's generics (desugared params included)
                        // as the leaf does.
                        for item in &mut modified_impl.items {
                            if let ImplItem::Fn(ImplItemFn { sig, .. }) = item {
                                qualify_apit_cyclic_bounds_super(sig, &replacing_table);
                                desugar_impl_trait_inputs(sig);
                            }
                        }

                        modified_impl.generics.params.push(parse_quote!(#{name!("Rank")}));
                        if modified_impl.generics.lt_token.is_none() {
                            modified_impl.generics.lt_token = Some(Default::default());
                            modified_impl.generics.gt_token = Some(Default::default());
                        }

                        let self_ranked_bound: WherePredicate = parse_quote!(
                            Self: #{name!("ranked_traits")}::#{name!("{}Ranked", &trait_.ident)}
                            #{impl_.trait_.as_ref().unwrap().1.segments.last().unwrap().arguments
                                .insert(*rank_loc, parse_quote!(#{name!("Rank")}))}
                        );
                        modified_impl.generics
                            .make_where_clause()
                            .predicates
                            .push(self_ranked_bound);

                        // With `support_infinite_cycle`, prepend the re-entry prologue to each
                        // method body, ahead of any call that could reach a floor. It holds rule
                        // 1 inline and a call to a shared per-impl fn that holds rule 2. Rule 2
                        // is the same for every method, so it is emitted once. The shared fn is a
                        // free fn: rule 2 never targets `Self`. It takes `impl_`'s generics with
                        // the cyclic bounds stripped. The caller has only the ranked form of the
                        // cyclic trait, so requiring the real one would raise the whole
                        // obligation chain again.
                        let mut register_once_item = TokenStream::new();
                        if args.support_infinite_cycle {
                            let rule1_ok = rule1_registration_ok(trait_, impl_, &replacing_table);
                            let extra = coverage.extra(&trait_.ident, impl_ix);
                            let (shared_regs, binder_lts) =
                                build_shared_registrations(
                                    impl_,
                                    &replacing_table,
                                    &decycle_path,
                                    &settled,
                                    extra,
                                );
                            let register_once_fn =
                                name!("__dcl_register_once_{}_{}", &trait_.ident, impl_ix);
                            // A kept bound may mention bare `Self` (`where Self: Debug`). This fn
                            // is free, so substitute the impl's self type (E0411).
                            let mut stripped = subst_bare_self_in_generics(
                                &remove_cyclic_bounds(&impl_.generics, &replacing_table, false),
                                &impl_.self_ty,
                            );
                            // In `shadowing_module` a bare kept foreign premise would name the
                            // empty dummy, so requalify it to `super::Tr`.
                            requalify_foreign_premises(&mut stripped, &replacing_table);
                            // Declare the HRTB binder lifetimes before the type params (inserted
                            // in reverse to keep their order). The call site turbofishes only
                            // type and const args, so inference fills these; the registry key
                            // erases lifetimes anyway.
                            for lt in binder_lts.into_iter().rev() {
                                stripped.params.insert(0, lt);
                            }
                            if stripped.lt_token.is_none() && !stripped.params.is_empty() {
                                stripped.lt_token = Some(Default::default());
                                stripped.gt_token = Some(Default::default());
                            }
                            // No return value: the caller's `scope()` guard rolls these
                            // registrations back.
                            register_once_item = quote! {
                                #[doc(hidden)]
                                #[allow(non_snake_case, unused, dead_code)]
                                fn #register_once_fn #{stripped.impl_generics()} ()
                                #{&stripped.where_clause}
                                {
                                    #shared_regs
                                }
                            };
                            let call_targs = type_const_idents(&impl_.generics);
                            for item in modified_impl.items.iter_mut() {
                                if let ImplItem::Fn(ImplItemFn {
                                    attrs, sig, block, ..
                                }) = item
                                {
                                    // Symbol attrs (`#[no_mangle]`) belong only on the final
                                    // impl; on the ranked copies every rank would claim the
                                    // same symbol.
                                    attrs.retain(|a| !crate::is_symbol_attr(a));
                                    // Splice the user's statements into this block rather than
                                    // nesting their `{ ... }`, which would be a redundant block.
                                    // Nothing follows them, so order and scope are unchanged.
                                    let old_stmts = block.stmts.clone();
                                    let rule1_regs = if rule1_ok {
                                        let rt = quote!(#{name!("ranked_traits")});
                                        build_self_registrations(
                                            trait_,
                                            impl_,
                                            sig,
                                            &rt,
                                            &decycle_path,
                                        )
                                    } else {
                                        TokenStream::new()
                                    };
                                    let super_regs = build_supertrait_registrations(
                                        trait_,
                                        impl_,
                                        &replacing_table,
                                        &decycle_path,
                                    );
                                    // Rule 2 for generic cyclic methods: only this method's
                                    // body can name the callee's method type arguments.
                                    let rule2_generic_regs =
                                        build_cross_edge_generic_registrations(
                                            impl_,
                                            &replacing_table,
                                            sig,
                                            &decycle_path,
                                            &settled,
                                            extra,
                                        );
                                    // Open a registration scope first and hold it for the rest
                                    // of the body. Everything registered below is rolled back
                                    // when this frame exits, even on unwind, so a nested descent
                                    // cannot leave this frame's floor pointing at another
                                    // closure's fn. Bind it to a name: `let _ = ..` would drop
                                    // it at once.
                                    let scope_guard = name!("__dcl_reentry_scope");
                                    *block = parse_quote! {
                                        {
                                            let #scope_guard = #decycle_path::__reentry::scope();
                                            #rule1_regs
                                            #super_regs
                                            #rule2_generic_regs
                                            #register_once_fn
                                            #(if !call_targs.is_empty()) { ::<#(#call_targs),*> }
                                            ();
                                            #(for stmt in &old_stmts) { #stmt }
                                        }
                                    };
                                }
                            }
                        }

                        quote!(
                            // Copy the impl's `#[cfg]`s onto the register-once fn: its
                            // registrations name this impl's types, so they must go away with a
                            // cfg-gated impl. `modified_impl` keeps its own attrs.
                            #(for a in &crate::extract_cfg_attrs(&impl_.attrs)) { #a }
                            #register_once_item
                            #[allow(unused_variables, unused_unsafe, unused_mut)]
                            #modified_impl
                        )
                    }
                }
            }
        }

        // Final impls: implement original traits by delegating to ranked traits.
        // These are outside shadowing_module so original trait names are visible.
        #(for (trait_, rank_loc, impls) in in_order.iter().copied()) {
            #(for (impl_ix, impl_) in impls.iter().enumerate()) {
                // Keep a bare-param cyclic bound (`impl<T: Cb>`) on the final header. The real
                // `T: Cb` lets the bare-param registrations name `Self: Ca` where it holds.
                #(let g = remove_cyclic_bounds(&impl_.generics, &replacing_table, true)) {
                    // The `Self: T` prologue, only with `support_infinite_cycle`: for an impl
                    // that has a bare-param cyclic bound, and for one whose ranked frames cannot
                    // register their own re-entry fn (`coverage`).
                    #(let bareparam = (args.support_infinite_cycle
                        && (impl_has_bare_param_cyclic_bound(impl_, &replacing_table)
                            || coverage.registers_on_entry(&trait_.ident, impl_ix)))
                        .then(|| (
                            trait_,
                            &decycle_path,
                            entry_param_registrations(impl_, &replacing_table, &decycle_path),
                        ))) {
                    #(for attr in &impl_.attrs) { #attr }
                    // This impl only delegates, so a `mut` or binding on a forwarded param is
                    // unused here. Allow it so `#![deny(warnings)]` crates still build.
                    #[allow(unused_mut, unused_variables)]
                    #{&impl_.defaultness} #{&impl_.unsafety} impl #{g.impl_generics()}
                    #{&trait_.ident}
                    #{&impl_.trait_.as_ref().unwrap().1.segments.last().unwrap().arguments}
                    for #{&impl_.self_ty} #{g.push_predicate(parse_quote!(
                        Self: #{name!("shadowing_module")}::#{name!("ranked_traits")}::#{name!("{}Ranked", &trait_.ident)}
                        #{impl_.trait_.as_ref().unwrap().1.segments.last().unwrap().arguments.insert(*rank_loc, initial_rank.clone())}
                    )).where_clause}
                    {
                        #{emit_impl_items_delegate(
                            impl_,
                            trait_,
                            quote!(
                                <Self as #{name!("shadowing_module")}::#{name!("ranked_traits")}::#{name!("{}Ranked", &trait_.ident)}
                                #{impl_.trait_.as_ref().unwrap().1.segments.last().unwrap().arguments.insert(*rank_loc, initial_rank.clone())} >
                            ),
                            bareparam,
                        )}
                    }
                    }
                }
            }
        }
    }
}

// The receiving end of traits that reach a `#[decycle] use` through an announce trampoline. A
// trait is announced where it is defined (`#[announce(announce = ::decycle::announce)]`,
// optionally with `mock = path` and `decycle::check`).

/// The carried item of one trampoline entry, as a trait. A non-trait is rejected at the user's
/// `#[decycle] use` (`entry.key`), not at the definition, which may be in another crate.
///
/// The item is the one a callback emits (`Entry::item_resolved`), so a `repeater`'s relative
/// types are resolved and its table's errors are reported.
fn entry_trait(entry: &announce::format::Entry) -> ItemTrait {
    match entry.item_resolved() {
        Ok(Item::Trait(t)) => t,
        Err(errors) if matches!(entry.item(), Ok(Item::Trait(_))) => {
            for e in errors {
                proc_macro_error::emit_error!(e.span(), "{}", e);
            }
            proc_macro_error::abort_if_dirty();
            unreachable!()
        }
        _ => abort!(
            syn::spanned::Spanned::span(&entry.key),
            "#[decycle] use: `{}` is not a trait",
            template_quote::ToTokens::to_token_stream(&entry.key).to_string()
        ),
    }
}

/// The name the module spells a carried trait by, in its `impl Tr for X` and bounds.
///
/// The module's impls are matched to the carried trait by name. That name is the last segment of
/// the `#[decycle] use` path, or its `as` alias. `renames` holds the module's `(original, local)`
/// pairs.
///
/// A stand-in (an entry with a `mock(path)` META, from `#[announce(mock = path)]`) is the real
/// trait at `path`. So it must be reached under `path`'s last segment or an alias. Otherwise the
/// module's impls are not the stand-in's, which is an error.
fn carried_name(
    entry: &announce::format::Entry,
    item_ident: &Ident,
    renames: &[(Ident, Ident)],
) -> Ident {
    let mock = entry.mock();
    let Some(used) = entry
        .key
        .path()
        .segments
        .last()
        .map(|seg| seg.ident.clone())
    else {
        return item_ident.clone();
    };
    let Some(path) = mock else {
        return used;
    };
    let own = &path
        .segments
        .last()
        .unwrap_or_else(|| abort!(path, "decycle: empty `mock` path"))
        .ident;
    if used == *own || renames.iter().any(|(_, local)| *local == used) {
        return used;
    }
    abort!(
        syn::spanned::Spanned::span(&entry.key),
        "#[decycle] use: the stand-in `{}` is reached under a name other than `{}`, the trait it stands in for, and is not renamed", used, own;
        help = "the module's `impl {} for ..` is matched to the trait by name, so give the `use` that name: `#[decycle] use path::to::{} as {};` (the real trait must be in scope under that name too, unless the stand-in imports it)", own, used, own
    )
}

/// Receives one trampoline entry at `__finalize`: the announced trait, with its generic params
/// renamed to decycle's random names, named as the module spells it.
///
/// The trait is marked with `CARRIED_ATTR`, so its `#[decycle] use ... as` rename is applied only
/// here. An entry with a `mock(path)` META also records an absolute `path` (`MOCK_ATTR`) for the
/// places that name the trait itself.
pub(crate) fn receive_carried_trait(
    entry: &announce::format::Entry,
    renames: &[(Ident, Ident)],
) -> ItemTrait {
    let mut trait_item = entry_trait(entry);
    let mut renamer = crate::randomize_impl_generics(&mut trait_item.generics, crate::get_random());
    syn::visit_mut::VisitMut::visit_item_trait_mut(&mut renamer, &mut trait_item);
    trait_item.ident = carried_name(entry, &trait_item.ident, renames);
    if let Some(path) = entry.mock() {
        if is_absolute(&path) {
            let attr = Ident::new(MOCK_ATTR, Span::call_site());
            trait_item.attrs.push(syn::parse_quote!(#[#attr(#path)]));
        }
    }
    let attr = Ident::new(CARRIED_ATTR, Span::call_site());
    trait_item.attrs.push(syn::parse_quote!(#[#attr]));
    trait_item
}

/// The inert attribute `receive_carried_trait` puts on every carried trait: its entry's
/// `#[decycle] use ... as` rename is applied. Read it with `is_carried`.
pub(crate) const CARRIED_ATTR: &str = "__decycle_carried";

/// Whether `trait_item` came from a trampoline and so already bears the name its module spells.
pub(crate) fn is_carried(trait_item: &ItemTrait) -> bool {
    trait_item
        .attrs
        .iter()
        .any(|a| a.path().is_ident(CARRIED_ATTR))
}

/// The inert attribute `receive_carried_trait` puts on a carried stand-in to record its real
/// trait's absolute path. `finalize` never re-emits a carried trait's attributes, so it stays
/// inside the `ItemTrait`. Read it with `mock_path`.
pub(crate) const MOCK_ATTR: &str = "__decycle_mock";

/// The real trait's absolute path of a carried stand-in trait (`mock(path)` META), if any.
pub(crate) fn mock_path(trait_item: &ItemTrait) -> Option<Path> {
    trait_item
        .attrs
        .iter()
        .find(|a| a.path().is_ident(MOCK_ATTR))
        .and_then(|a| a.parse_args::<Path>().ok())
}

/// `::a::b`, `crate::..` or `$crate::..` (what announce turns the definer's `crate::` into): a
/// path that names the same item from any module.
fn is_absolute(path: &Path) -> bool {
    path.leading_colon.is_some()
        || path
            .segments
            .first()
            .is_some_and(|s| s.ident == "crate" || s.ident == "$crate")
}

#[cfg(test)]
mod tests {
    use super::{finalize, FinalizeArgs};
    use syn::{ItemImpl, ItemTrait, Path};
    use template_quote::quote;

    fn squish(s: &str) -> String {
        s.chars().filter(|c| !c.is_whitespace()).collect()
    }

    /// A proven Ca/Cb two-trait cycle fixture for the programmatic-`finalize` tests, parameterized
    /// on `support_infinite_cycle`.
    fn d1_cycle_args(support_infinite_cycle: bool) -> (FinalizeArgs, ItemTrait, ItemTrait) {
        let ca_trait: ItemTrait = parse_quote! {
            pub trait Ca { fn ca(&self, n: usize) -> usize; }
        };
        let cb_trait: ItemTrait = parse_quote! {
            pub trait Cb { fn cb(&self, n: usize) -> usize; }
        };
        let ca_impl: ItemImpl = parse_quote! {
            impl Ca for A where B: Cb {
                fn ca(&self, n: usize) -> usize {
                    if n == 0 { 0 } else { B.cb(n - 1) + 1 }
                }
            }
        };
        let cb_impl: ItemImpl = parse_quote! {
            impl Cb for B where A: Ca {
                fn cb(&self, n: usize) -> usize {
                    if n == 0 { 0 } else { A.ca(n - 1) + 1 }
                }
            }
        };
        let args = FinalizeArgs {
            working_list: Vec::new(),
            traits: vec![ca_trait.clone(), cb_trait.clone()],
            contents: vec![ca_impl, cb_impl],
            recurse_level: 1,
            support_infinite_cycle,
            renames: Vec::new(),
            also_rank: Vec::new(),
            decycle_path: Some(parse_quote!(::decycle)),
        };
        (args, ca_trait, cb_trait)
    }

    /// Locks the rank encoding: `floor_rank`/`rank_succ`/`initial_rank` must produce the tuples
    /// decycle spells in its own output — leaf at `Ranked<()>`, Final entry at `Ranked<((),)>` for
    /// `recurse_level = 1`.
    #[test]
    fn rank_encoding_lock() {
        let floor = super::floor_rank();
        let one = super::rank_succ(&floor);
        let two = super::rank_succ(&one);
        assert_eq!(floor, parse_quote!(()));
        assert_eq!(one, parse_quote!(((),)));
        assert_eq!(two, parse_quote!((((),),)));
        assert_eq!(super::initial_rank(0), floor);
        assert_eq!(super::initial_rank(1), one);
        assert_eq!(super::initial_rank(2), two);

        let (args, ca_trait, _) = d1_cycle_args(false);
        let out = finalize(args).to_string();
        let hay = squish(&out);
        let ranked_ca = super::ranked_trait_name(&ca_trait.ident);
        let sm = super::shadowing_module_name();
        let rm = super::ranked_traits_module_name();
        // Leaf: `impl CaRanked<()> for A` — rank_loc 0 on a generics-free trait, rank spelled
        // exactly `floor_rank()`.
        let leaf = squish(&quote!(#ranked_ca<()> for A).to_string());
        assert!(
            hay.contains(&leaf),
            "leaf floor rank is not spelled `()`:\n{}",
            out
        );
        // Final: `Self: shadowing_module::ranked_traits::CaRanked<((),)>` — exactly
        // `initial_rank(1)`.
        let fin = squish(&quote!(#sm::#rm::#ranked_ca<((),)>).to_string());
        assert!(
            hay.contains(&fin),
            "Final initial rank is not spelled `((),)`:\n{}",
            out
        );
    }

    /// Every floor has its decoy twin (`decoy_rank`) in both modes: the same header at the decoy
    /// rank, with the where-clause the floor keeps (a non-cyclic side bound here), and the decoy
    /// rank is declared once.
    #[test]
    fn floor_has_decoy_twin() {
        for support_infinite_cycle in [true, false] {
            let (mut args, ca_trait, cb_trait) = d1_cycle_args(support_infinite_cycle);
            args.contents[0] = parse_quote! {
                impl Ca for A where B: Cb, A: ::core::fmt::Debug {
                    fn ca(&self, n: usize) -> usize {
                        if n == 0 { 0 } else { B.cb(n - 1) + 1 }
                    }
                }
            };
            // `B`'s frame registers `A`'s re-entry fn, so it states `A`'s side bound too (premise
            // sharing runs before `finalize`).
            args.contents[1] = parse_quote! {
                impl Cb for B where A: Ca, A: ::core::fmt::Debug {
                    fn cb(&self, n: usize) -> usize {
                        if n == 0 { 0 } else { A.ca(n - 1) + 1 }
                    }
                }
            };
            let out = finalize(args).to_string();
            let hay = squish(&out);
            let decoy = super::decoy_rank_name();
            let decl = squish(&quote!(pub enum #decoy {}).to_string());
            assert_eq!(
                hay.matches(&decl).count(),
                1,
                "decoy rank not declared once:\n{}",
                out
            );
            let ranked_ca = super::ranked_trait_name(&ca_trait.ident);
            let ranked_cb = super::ranked_trait_name(&cb_trait.ident);
            for (floor, twin) in [
                (
                    quote!(#ranked_ca<()> for A where A: ::core::fmt::Debug),
                    quote!(#ranked_ca<#decoy> for A where A: ::core::fmt::Debug),
                ),
                (
                    quote!(#ranked_cb<()> for B),
                    quote!(#ranked_cb<#decoy> for B),
                ),
            ] {
                let (floor, twin) = (squish(&floor.to_string()), squish(&twin.to_string()));
                assert!(hay.contains(&floor), "no floor `{}`:\n{}", floor, out);
                assert!(hay.contains(&twin), "no decoy twin `{}`:\n{}", twin, out);
            }
            let body = squish("\"decycle: the decoy rank is never selected\"");
            assert_eq!(hay.matches(&body).count(), 2, "decoy bodies:\n{}", out);
        }
    }

    /// A hand-built registration (`fingerprint_expr` + `emit_registrations`) must match
    /// `finalize`'s own prologue and the floor's `lookup` key for the same (trait, method,
    /// target), token for token. This includes the sibling-scope spelling a wrapper macro emits.
    #[test]
    fn d1_hand_registration_byte_agrees_with_floor_lookup() {
        let (args, ca_trait, _) = d1_cycle_args(true); // unbounded: floors + registrations
        let out = finalize(args).to_string();
        let hay = squish(&out);

        let decycle_path: Path = parse_quote!(::decycle);
        let ca_ident = &ca_trait.ident;
        let m_sig: syn::Signature = parse_quote!(fn ca(&self, n: usize) -> usize);
        let (m_ident, m_generics) = (&m_sig.ident, &m_sig.generics); // non-generic

        // The fingerprint rule 1 and the floor use: target `Self`, sized, no trait args.
        let fp = super::fingerprint_expr(
            &decycle_path,
            &quote!(Self),
            false,
            &ca_trait.generics,
            &[],
            Some(m_generics),
        );

        // (1) Rule 1's registration, emitted inside `shadowing_module` with a bare
        // `ranked_traits` prefix, appears as is.
        let rm = super::ranked_traits_module_name();
        let rule1 = super::emit_registrations(
            &decycle_path,
            &quote!(#rm),
            &ca_trait,
            &quote!(Self),
            false,
            &[],
            [&m_sig],
        );
        assert!(
            hay.contains(&squish(&rule1.to_string())),
            "hand-built registration does not byte-agree with rule 1's prologue:\n{}",
            out
        );

        // (2) The sibling-scope spelling: the same statement with a `shadowing_module::` prefix.
        // The key is the same either way.
        let sm = super::shadowing_module_name();
        let hand = super::emit_registrations(
            &decycle_path,
            &quote!(#sm::#rm),
            &ca_trait,
            &quote!(Self),
            false,
            &[],
            [&m_sig],
        );
        let mk = super::reentry_marker_name(ca_ident, m_ident);
        let re = super::reentry_fn_name(ca_ident, m_ident);
        let expected_hand = quote! {
            #decycle_path::__reentry::register::<#sm::#rm::#mk<Self>>(
                #fp,
                #sm::#rm::#re::<Self> as *const ()
            );
        };
        assert_eq!(
            squish(&hand.to_string()),
            squish(&expected_hand.to_string())
        );

        // (3) The floor's lookup names the same marker and fingerprint. The floor lives in
        // `ranked_traits`, so it needs no prefix.
        let floor_lookup = quote!(
            #decycle_path::__reentry::lookup::<#mk<Self>>(#fp)
        );
        assert!(
            hay.contains(&squish(&floor_lookup.to_string())),
            "floor lookup key does not byte-agree with the registration recipe:\n{}",
            out
        );
    }

    /// `finalize`'s output must never leak the carrier machinery: no `#[macro_export]`, no
    /// `__finalize` call, no `crate_identity` literal. The caller emits the carrier.
    #[test]
    fn finalize_output_is_carrier_free() {
        // The `mutual_default` cycle of `tests/unbounded_reentry.rs`, built directly without the
        // attribute or a carrier.
        let ca_trait: ItemTrait = parse_quote! {
            pub trait Ca {
                fn ca(&self, n: usize) -> usize;
            }
        };
        let cb_trait: ItemTrait = parse_quote! {
            pub trait Cb {
                fn cb(&self, n: usize) -> usize;
            }
        };
        let ca_impl: ItemImpl = parse_quote! {
            impl Ca for A
            where
                B: Cb,
            {
                fn ca(&self, n: usize) -> usize {
                    if n == 0 {
                        0
                    } else {
                        B.cb(n - 1) + 1
                    }
                }
            }
        };
        let cb_impl: ItemImpl = parse_quote! {
            impl Cb for B
            where
                A: Ca,
            {
                fn cb(&self, n: usize) -> usize {
                    if n == 0 {
                        0
                    } else {
                        A.ca(n - 1) + 1
                    }
                }
            }
        };
        let args = FinalizeArgs {
            working_list: Vec::new(),
            traits: vec![ca_trait, cb_trait],
            contents: vec![ca_impl, cb_impl],
            recurse_level: 1,
            support_infinite_cycle: false,
            renames: Vec::new(),
            also_rank: Vec::new(),
            // Spelled without "decycle" so the `crate_identity` check below cannot match it.
            decycle_path: Some(parse_quote!(::__dcl_bridge_root)),
        };
        let out = finalize(args).to_string();
        assert!(
            !out.contains("macro_export"),
            "finalize leaked a #[macro_export]"
        );
        assert!(
            !out.contains("__finalize"),
            "finalize leaked a carrier re-emit"
        );
        // The carrier emits `crate_identity` as the literal `"decycle"`, quotes included. The
        // word alone appears in the output (`"decycle: cycle limit reached"`), so match the
        // whole quoted literal.
        let quoted_crate_identity = format!("\"{}\"", crate::get_crate_identity());
        assert!(
            !out.contains(&quoted_crate_identity),
            "finalize leaked the crate_identity literal"
        );
    }

    /// `ranked_trait_name` and `ranked_trait_path` must predict the exact name and path `finalize`
    /// mints for a ranked twin. A caller writes a rank-preserving wrapper impl before calling
    /// `finalize`, so it cannot read them from the output.
    #[test]
    fn ranked_trait_bridge_matches_finalize_output() {
        let ca_trait: ItemTrait = parse_quote! {
            pub trait Ca {
                fn ca(&self, n: usize) -> usize;
            }
        };
        let cb_trait: ItemTrait = parse_quote! {
            pub trait Cb {
                fn cb(&self, n: usize) -> usize;
            }
        };
        let ca_impl: ItemImpl = parse_quote! {
            impl Ca for A
            where
                B: Cb,
            {
                fn ca(&self, n: usize) -> usize {
                    if n == 0 {
                        0
                    } else {
                        B.cb(n - 1) + 1
                    }
                }
            }
        };
        let cb_impl: ItemImpl = parse_quote! {
            impl Cb for B
            where
                A: Ca,
            {
                fn cb(&self, n: usize) -> usize {
                    if n == 0 {
                        0
                    } else {
                        A.ca(n - 1) + 1
                    }
                }
            }
        };
        let args = FinalizeArgs {
            working_list: Vec::new(),
            traits: vec![ca_trait.clone(), cb_trait.clone()],
            contents: vec![ca_impl, cb_impl],
            recurse_level: 1,
            support_infinite_cycle: false,
            renames: Vec::new(),
            also_rank: Vec::new(),
            decycle_path: Some(parse_quote!(::decycle)),
        };
        let out = finalize(args).to_string();

        // A generics-free trait gets its rank param at position 0.
        for trait_ in [&ca_trait, &cb_trait] {
            assert_eq!(
                super::ranked_trait_rank_loc(trait_),
                0,
                "a plain, generics-free trait's rank param always lands at position 0"
            );

            let ranked_ident = super::ranked_trait_name(&trait_.ident);
            let expected_decl = format!("pub trait {}", ranked_ident);
            assert!(
                out.contains(&expected_decl),
                "expected `{}` (predicted by `ranked_trait_name`) in finalize's own output:\n{}",
                expected_decl,
                out
            );
        }

        let shadowing = super::shadowing_module_name();
        let ranked_mod = super::ranked_traits_module_name();
        assert!(out.contains(&format!("mod {}", shadowing)));
        assert!(out.contains(&format!("mod {}", ranked_mod)));

        // Compare `Path`s, not strings: `quote!`'s `::` spacing varies.
        let path = super::ranked_trait_path(&ca_trait.ident);
        let ranked_ca = super::ranked_trait_name(&ca_trait.ident);
        let expected_path: Path = parse_quote!(#shadowing::#ranked_mod::#ranked_ca);
        assert_eq!(path, expected_path);
    }

    #[test]
    fn a_side_bound_is_written_with_its_binder_apart_from_the_registering_impl() {
        // `Group`'s `for<'x> &'x A: Debug`, reached from `impl<'x> .. for Stmt` with `A = &'x str`.
        // Written back with the user's `'x` it would capture `Stmt`'s (`for<'x> &'x &'x str`, and
        // E0496 where `Stmt` states it).
        let written = |bt: syn::Type, a: syn::Type| {
            let binder: syn::BoundLifetimes = parse_quote!(for<'x>);
            let tb: syn::TraitBound = parse_quote!(::core::fmt::Debug);
            let mut subst = crate::unify::Subst::new();
            subst.insert("A".to_string(), crate::unify::Value::Type(a));
            let avoid = ["'x".to_string()].into_iter().collect();
            let group: syn::Type = parse_quote!(Group);
            let b = super::side_bound(&bt, Some(&binder), &tb, &group, Some(&subst), &avoid);
            (squish(&b.key), squish(&b.written.to_string()))
        };
        let (key, shown) = written(parse_quote!(&'x A), parse_quote!(&'x str));
        assert_eq!(shown, "for<'x1>&'x1&'xstr:::core::fmt::Debug");
        assert_eq!(
            key,
            "for<'__decycle_b0>&'__decycle_b0&'xstr:core::fmt::Debug"
        );
        // The registering impl's `'x` alone is reason enough.
        let (_, shown) = written(parse_quote!(&'x A), parse_quote!(u8));
        assert_eq!(shown, "for<'x1>&'x1u8:::core::fmt::Debug");
        // A binder that clashes with nothing keeps its name.
        let binder: syn::BoundLifetimes = parse_quote!(for<'y>);
        let tb: syn::TraitBound = parse_quote!(Clone);
        let bt: syn::Type = parse_quote!(&'y u8);
        let group: syn::Type = parse_quote!(Group);
        let b = super::side_bound(&bt, Some(&binder), &tb, &group, None, &Default::default());
        assert_eq!(squish(&b.written.to_string()), "for<'y>&'yu8:Clone");
    }
}
