//! The flatten-bounds engine (`#[decycle(flatten_bounds)]`), after the `coinduction` crate.
//!
//! It reads the whole obligation graph of each impl from what the module and the definitions it
//! uses say, and peels nothing:
//!
//! - the impls of the module;
//! - the rules of a trait, `#[announce(meta = decycle::rules((<pattern>) => { <predicates> }))]`
//!   on its definition;
//! - the impls of an announced type, which a `#[decycle(flatten_bounds)]` module adds to the
//!   announcement of each of its announced structs, enums and unions (`decycle::impls(..)`).
//!
//! The module marks the traits it works on as the other engines do (`#[decycle] trait`,
//! `#[decycle] use`). A `#[decycle] use` may also bring in an announced type, whose impls the
//! module then follows. The definitions of what the `#[decycle] use` items name are fetched with
//! one announce chain, which ends in `decycle::__flatten_bounds`. It solves the impls: each bound
//! on a cycle is replaced by the bounds that the cycle depends on outside itself. The output is the
//! impls with these `where` clauses, and nothing else: no helper trait, nothing at run time.
//!
//! [`process_module_with_graph`] rewrites a module from a [`Graph`](crate::analysis::Graph)
//! instead, as the other engines' `process_module_with_graph` do. A graph of
//! [`analyze_announced`](crate::analysis::analyze_announced) follows the bounds the way this
//! engine does, from announce data that a macro of one's own fetches
//! ([`fetch_announced`](crate::analysis::fetch_announced),
//! [`read_announced`](crate::analysis::read_announced)).

pub(crate) mod announced;
pub(crate) mod graph;
pub(crate) mod rules;
pub(crate) mod solve;
#[cfg(test)]
mod tests;

use proc_macro2::{Span, TokenStream};
use proc_macro_error::abort;
use std::collections::HashSet;
use syn::parse::{Parse, ParseStream};
use syn::visit_mut::VisitMut;
use syn::*;
use template_quote::{quote, ToTokens};

use crate::analysis::AnnouncedTrait;

/// The first token of the state that the module passes to `__flatten_bounds`.
const STATE_TAG: &str = "decycle-flatten-bounds";

/// An error of the reading and solving that the engine shares with [`crate::analysis`]: a message
/// at some tokens, and a help. The engine aborts with it ([`abort`](Self::abort)), and the API of
/// `crate::analysis` returns it as a [`syn::Error`] ([`into_syn`](Self::into_syn)).
pub(crate) struct Failure {
    at: proc_macro_error::SpanRange,
    message: String,
    help: Option<String>,
}

impl std::fmt::Debug for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Failure")
            .field("message", &self.message)
            .field("help", &self.help)
            .finish()
    }
}

impl Failure {
    /// The error `message` at `span`.
    pub(crate) fn new(span: Span, message: impl Into<String>) -> Self {
        Failure {
            at: proc_macro_error::SpanRange::single_span(span),
            message: message.into(),
            help: None,
        }
    }

    /// The error `message` at `tokens`, from the first to the last.
    pub(crate) fn spanned(tokens: &impl ToTokens, message: impl Into<String>) -> Self {
        let mut spans = tokens.to_token_stream().into_iter().map(|tt| tt.span());
        let first = spans.next().unwrap_or_else(Span::call_site);
        let last = spans.last().unwrap_or(first);
        Failure {
            at: proc_macro_error::SpanRange { first, last },
            message: message.into(),
            help: None,
        }
    }

    /// The error with the help `help`.
    pub(crate) fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    /// Report the error, as `abort!` does. Needs a `#[proc_macro_error]` entry point.
    pub(crate) fn abort(self) -> ! {
        match self.help {
            Some(help) => abort!(self.at, "{}", self.message; help = "{}", help),
            None => abort!(self.at, "{}", self.message),
        }
    }

    /// The error as a [`syn::Error`], its help after the message, as `proc_macro_error` writes it
    /// on stable.
    pub(crate) fn into_syn(self) -> Error {
        let message = match &self.help {
            Some(help) => format!("{}\n\n  = help: {}\n", self.message, help),
            None => self.message,
        };
        let ends: TokenStream = [self.at.first, self.at.last]
            .into_iter()
            .map(|span| proc_macro2::TokenTree::Ident(Ident::new("x", span)))
            .collect();
        Error::new_spanned(ends, message)
    }
}

/// Apply `#[decycle(flatten_bounds)]` to `module`, for macro authors. `decycle` is the path to the
/// decycle crate. It reports its errors through `proc_macro_error`, so call it from a
/// `#[proc_macro_error]` entry point. A module with `#[decycle] use` items ends its announce chain
/// in `<decycle>::__flatten_bounds`.
pub fn process_module(module: ItemMod, decycle: &Path) -> TokenStream {
    process(module, None, decycle, true)
}

/// `process_module` for `#[decycle(flatten_bounds, module = path)]`. The items emitted as written,
/// and the impls added to the announcements of the module's types, name the module's own types
/// and traits by `<module_path>::X`.
pub fn process_module_at(module: ItemMod, module_path: &Path, decycle: &Path) -> TokenStream {
    process(module, Some(module_path), decycle, true)
}

/// [`process_module`], with the cycles taken from `graph`, not from the impls, rules and
/// announced types the module's markers name. For a graph of
/// [`analyze_announced`](crate::analysis::analyze_announced), built from announce data the way
/// this engine follows bounds.
///
/// The impl of each `in_module = true` node is found by its whole header (generic parameters, self
/// type and trait, token for token), as `unroll_traits::process_module_with_graph` finds it: impls
/// with one header (one per `#[cfg]`, say) take the nodes of that header in order, or all take its
/// one node. Each one is rewritten from the graph alone, as this engine rewrites an impl:
///
/// - Its view of the graph is the nodes reached from its node, not through the `in_module = true`
///   node of another impl with generic parameters (an elided lifetime in the header, as in
///   `impl Tr for &Foo`, is one). What an `in_module = false` node needs from such an impl, the
///   predicates it fills in, are nodes in its own impl's terms, with edges of their own. An impl
///   with no parameters is seen through: its nodes are in no one's terms, but for `Self`, which is
///   its type. A bound of one of them that names `Self` is not written in another impl: that impl
///   states it, as a fact with no parameters, which rustc checks there.
/// - The where clause of an `in_module = false` node holds its leaves: an empty one says it needs
///   nothing, and `None` says that they are not known. For such a node on a cycle, what it needs
///   is read from each impl of the module that proves it, one way: each predicate must be an edge
///   of the node, or hold anyway (`Stmt: Sized`). An impl with no parameters that it has an edge
///   to shows what it needs in its own node.
/// - Each bound of the impl that stands for a node on a cycle of that view (a node its node has
///   an edge to, with the bound's `for<..>`, type and trait, `Self` read as the impl's type) is
///   replaced, where the impl writes it, by what the cycle depends on outside itself: the premises
///   of the other impls on it, the leaves in the where clauses of its `in_module = false` nodes,
///   and a bound for each edge that leaves the cycle, to a node that does not hold (its
///   `binder ty: trait_path`). A node holds when its where clause is empty and says so (`None` for
///   an impl, an empty where clause for an `in_module = false` node), it has no edge to another
///   impl with parameters, and all its edges go to nodes that hold.
/// - A bound that a bound under `for<..>` in the rewritten clause states already is dropped, as
///   this engine drops it (rustc finds the two ambiguous). The other bounds, and the spelling of
///   the impl, stay as written.
///
/// The output is the module with its `#[decycle]` markers taken and these impls: no helper trait,
/// no `unsafe`, nothing at run time. So a module may spell its traits and types by any path, as
/// generated code does.
///
/// A bound on a cycle is never replaced without something that the cycle needs: that impl would
/// hold where it does not, and a body or a caller could pick another method, so the program would
/// compile and do something else. So it is a compile error when a node on the cycle does not say
/// what it needs (`None`) and the graph does not show it either: a predicate of the impl that
/// proves it that is no edge of the node, a predicate that cannot be written in the impl being
/// rewritten (`T::Out` once `T` is a concrete type, `Self::Out` of another impl, a lifetime bound
/// under the cycle's `for<..>`), an associated-type constraint of the node (`Tr<Out = u8>`), or no
/// impl of the module that proves it. A graph of [`analyze_items`](crate::analysis::analyze_items)
/// has `None` in every `in_module = false` node, and fills in nothing through an impl with
/// parameters: a cycle through the `Wrap<Stmt>: Tr` of `impl<T: Tr + Clone> Tr for Wrap<T>` is an
/// error, as the graph does not show `Stmt: Clone`, where a graph of
/// [`analyze_announced`](crate::analysis::analyze_announced) has it. A bound that names an
/// associated type of a node on the impl's own cycle (`<Stmt as Tr>::Out: Clone`) is an error too:
/// rustc would prove the node to read the type, which needs the impl again (`E0275`).
///
/// A malformed graph is a compile error, as in `unroll_traits::process_module_with_graph`: a node
/// with an empty self type or trait, an `in_module = true` node whose self type is not a path, and
/// two or more `in_module = true` nodes of one header with another number of impls. It comes with
/// the module as given, its markers taken, and so do the errors above. There is no
/// `module = path` form, and no `#[cfg]` is evaluated: each impl given is an impl of the module.
pub fn process_module_with_graph(
    module: ItemMod,
    graph: &crate::analysis::Graph,
    decycle: &Path,
) -> TokenStream {
    match graph::rewrite(module.clone(), graph, decycle) {
        Ok(module) => module.into_token_stream(),
        Err(e) => {
            let e = e.to_compile_error();
            let module = crate::markers::without_markers(module, decycle);
            quote!(#e #module)
        }
    }
}

/// A `#[decycle]` trait of the module, as the state carries it to `__flatten_bounds`.
struct LocalTrait {
    ident: Ident,
    generics: Generics,
    /// The arguments of each `meta = decycle::rules(..)` of its announcements.
    rules: Vec<TokenStream>,
}

impl LocalTrait {
    /// The trait, its rules read. An error at the first rule that cannot be read.
    fn working(&self) -> std::result::Result<AnnouncedTrait, Failure> {
        let mut rules = Vec::new();
        for args in &self.rules {
            rules.extend(rules::parse_rules(args.clone(), &self.generics)?);
        }
        Ok(AnnouncedTrait {
            local: self.ident.clone(),
            original: self.ident.clone(),
            rules,
        })
    }
}

/// The traits `traits`, their rules read. Aborts at the first rule that cannot be read.
fn working_traits(traits: &[LocalTrait]) -> Vec<AnnouncedTrait> {
    traits
        .iter()
        .map(LocalTrait::working)
        .collect::<std::result::Result<_, _>>()
        .unwrap_or_else(|failure| failure.abort())
}

/// What the module passes to `__flatten_bounds` (the REST of the announce chain): its `#[decycle]`
/// traits, the impls that take part, and its types that are always sized
/// ([`solve::module_sized_types`]).
struct State {
    traits: Vec<LocalTrait>,
    impls: Vec<ItemImpl>,
    sized: Vec<Ident>,
}

impl ToTokens for State {
    fn to_tokens(&self, tokens: &mut TokenStream) {
        let version = env!("CARGO_PKG_VERSION");
        tokens.extend(quote! {
            #STATE_TAG #version
            {
                #(for t in &self.traits) {
                    trait #{&t.ident} #{&t.generics} { #(for r in &t.rules) { [#r] } }
                }
            }
            { #(for im in &self.impls) { #im } }
            [ #(for s in &self.sized) { #s } ]
        });
    }
}

impl Parse for State {
    fn parse(input: ParseStream) -> Result<Self> {
        let tag: LitStr = input.parse()?;
        let version: LitStr = input.parse()?;
        if tag.value() != STATE_TAG || version.value() != env!("CARGO_PKG_VERSION") {
            return Err(Error::new(
                version.span(),
                format!(
                    "decycle: version mismatch: expected '{}', got '{}'",
                    env!("CARGO_PKG_VERSION"),
                    version.value()
                ),
            ));
        }
        let content;
        braced!(content in input);
        let mut traits = Vec::new();
        while !content.is_empty() {
            content.parse::<Token![trait]>()?;
            let ident = content.parse()?;
            let generics = content.parse()?;
            let body;
            braced!(body in content);
            let mut rules = Vec::new();
            while !body.is_empty() {
                let rule;
                bracketed!(rule in body);
                rules.push(rule.parse()?);
            }
            traits.push(LocalTrait {
                ident,
                generics,
                rules,
            });
        }
        let content;
        braced!(content in input);
        let mut impls = Vec::new();
        while !content.is_empty() {
            impls.push(content.parse()?);
        }
        let content;
        bracketed!(content in input);
        let mut sized = Vec::new();
        while !content.is_empty() {
            sized.push(content.parse()?);
        }
        Ok(State {
            traits,
            impls,
            sized,
        })
    }
}

/// Whether `im` takes part: an impl (not a negative one) of a trait the module works on, named as
/// the module names it, bare or as `self::Name`. An impl of a trait named by another path
/// (`impl path::Tr for X`) is the opt-out, and is emitted as written.
fn takes_part(im: &ItemImpl, working: &HashSet<Ident>) -> bool {
    matches!(&im.trait_, Some((None, path, _))
        if crate::names::bare_ident(path).is_some_and(|ident| working.contains(ident)))
}

/// The names of the traits that `items` mark (`#[decycle] trait`, `#[decycle] use`), the markers
/// left in place.
fn marked_names(items: &[Item], decycle_crate: &Ident) -> HashSet<Ident> {
    let marked = |attrs: &[Attribute]| {
        attrs
            .iter()
            .any(|a| crate::names_decycle_attribute(a, Some(decycle_crate)))
    };
    let mut out = HashSet::new();
    for item in items {
        match item {
            Item::Trait(t) if marked(&t.attrs) => {
                out.insert(t.ident.clone());
            }
            Item::Use(u) if marked(&u.attrs) => {
                out.extend(crate::names::use_names(&u.tree).cloned())
            }
            _ => {}
        }
    }
    out
}

/// Whether `item` is an impl that takes part, under `#[cfg(..)]` (also inside `cfg_attr`).
fn is_conditional(item: &Item, working: &HashSet<Ident>) -> bool {
    matches!(item, Item::Impl(im)
        if takes_part(im, working) && im.attrs.iter().any(|a| cfg_condition(&a.meta).is_some()))
}

/// The condition under which the attribute `meta` keeps its item, if it can remove it, and
/// `meta` without what removes it (`None` when nothing is left): `P` for `cfg(P)`, and
/// `any(not(Q), all(..))` for `cfg_attr(Q, ..)` that holds such attributes.
fn cfg_condition(meta: &Meta) -> Option<(TokenStream, Option<Meta>)> {
    if meta.path().is_ident("cfg") {
        let list = meta
            .require_list()
            .unwrap_or_else(|e| abort!(e.span(), "{}", e));
        return Some((list.tokens.clone(), None));
    }
    let (predicate, metas) = announced::cfg_attr_parts(meta)?;
    let mut conditions = Vec::new();
    let mut rest = syn::punctuated::Punctuated::<Meta, Token![,]>::new();
    for meta in metas {
        match cfg_condition(&meta) {
            Some((condition, left)) => {
                conditions.push(condition);
                rest.extend(left);
            }
            None => rest.push(meta),
        }
    }
    if conditions.is_empty() {
        return None;
    }
    let rest = (!rest.is_empty()).then(|| parse_quote!(cfg_attr(#predicate, #rest)));
    Some((quote!(any(not(#predicate), all(#(#conditions),*))), rest))
}

/// Evaluate the `#[cfg(..)]` of the impls that take part in `module`, also a `cfg` inside
/// `#[cfg_attr(..)]`, and apply the attribute again to the module with the impls that exist. An
/// attribute macro sees the impls that a `cfg` removes, and they would take part in the solving
/// and in the impls announced for the types. Other items keep their `cfg`s, for rustc.
///
/// The `cfg`s are evaluated by a chain of `macro_rules!`, one for each conditional impl: the one
/// defined under `#[cfg(P)]` adds the impl to the items it passes on, and the one under
/// `#[cfg(not(P))]` drops it. Each one then adds the items up to the next conditional impl, so
/// that the items keep their order, which decides the impl that a bound is followed through. The
/// last one emits the module. The items are passed as input, so that a `$` in them is not read by
/// the chain.
fn eval_cfg_impls(
    module: &ItemMod,
    module_path: Option<&Path>,
    decycle: &Path,
    working: &HashSet<Ident>,
) -> TokenStream {
    let nonce = crate::identity_to_u64(&module.to_token_stream().to_string());
    let module_name = syn::ext::IdentExt::unraw(&module.ident);
    let name =
        |ix: usize| crate::suffixed_ident(&format!("__decycle_cfg_{}_{}_", module_name, ix), nonce);
    let (inner_attrs, outer_attrs): (Vec<_>, Vec<_>) = module
        .attrs
        .iter()
        .partition(|attr| matches!(attr.style, AttrStyle::Inner(_)));
    // The conditional impls, each with its condition, and the items before, between and after
    // them.
    let mut conditional: Vec<(TokenStream, ItemImpl)> = Vec::new();
    let mut chunks: Vec<Vec<&Item>> = vec![Vec::new()];
    for item in module.content.iter().flat_map(|(_, items)| items) {
        match item {
            Item::Impl(im) if is_conditional(item, working) => {
                let mut im = im.clone();
                let mut cfgs = Vec::new();
                for mut attr in std::mem::take(&mut im.attrs) {
                    match cfg_condition(&attr.meta) {
                        Some((condition, rest)) => {
                            cfgs.push(condition);
                            if let Some(rest) = rest {
                                attr.meta = rest;
                                im.attrs.push(attr);
                            }
                        }
                        None => im.attrs.push(attr),
                    }
                }
                conditional.push((quote!(all(#(#cfgs),*)), im));
                chunks.push(Vec::new());
            }
            _ => chunks.last_mut().expect("one chunk at least").push(item),
        }
    }
    let last = name(conditional.len());
    quote! {
        #(for (ix, (cfg, _)) in conditional.iter().enumerate()) {
            #[cfg(#cfg)]
            macro_rules! #{name(ix)} {
                (
                    [$($__decycle_items:tt)*] {$($__decycle_impl:tt)*}
                    {$($__decycle_next:tt)*} $($__decycle_rest:tt)*
                ) => {
                    #{name(ix + 1)}! {
                        [$($__decycle_items)* $($__decycle_impl)* $($__decycle_next)*]
                        $($__decycle_rest)*
                    }
                };
            }
            #[cfg(not(#cfg))]
            macro_rules! #{name(ix)} {
                (
                    [$($__decycle_items:tt)*] {$($__decycle_impl:tt)*}
                    {$($__decycle_next:tt)*} $($__decycle_rest:tt)*
                ) => {
                    #{name(ix + 1)}! {
                        [$($__decycle_items)* $($__decycle_next)*] $($__decycle_rest)*
                    }
                };
            }
        }
        macro_rules! #last {
            ([$($__decycle_items:tt)*]) => {
                #[#decycle::decycle(
                    flatten_bounds, decycle = #decycle
                    #(if let Some(module_path) = module_path) { , module = #module_path }
                )]
                #(#outer_attrs)*
                #{&module.vis} #{&module.unsafety} #{&module.mod_token} #{&module.ident} {
                    $($__decycle_items)*
                }
            };
        }
        #{name(0)}! {
            [ #(#inner_attrs)* #(for item in &chunks[0]) { #item } ]
            #(for (im, chunk) in conditional.iter().map(|(_, im)| im).zip(&chunks[1..])) {
                {#im} { #(for item in chunk) { #item } }
            }
        }
    }
}

/// Each trait named by a name that a `#[decycle] use` gives with `as` (`Cnt` in
/// `use super::Count as Cnt;`), named by the name it stands for (`Count`).
struct Unalias<'a>(&'a [(Ident, Ident)]);

impl Unalias<'_> {
    fn unalias(&self, path: &mut Path) {
        if path.leading_colon.is_some() || path.segments.len() != 1 {
            return;
        }
        let segment = &mut path.segments[0];
        if let Some((_, original)) = self.0.iter().find(|(local, _)| *local == segment.ident) {
            segment.ident = original.clone();
        }
    }
}

impl VisitMut for Unalias<'_> {
    fn visit_item_impl_mut(&mut self, im: &mut ItemImpl) {
        if let Some((_, path, _)) = &mut im.trait_ {
            self.unalias(path);
        }
        syn::visit_mut::visit_item_impl_mut(self, im);
    }
    fn visit_trait_bound_mut(&mut self, tb: &mut TraitBound) {
        self.unalias(&mut tb.path);
        syn::visit_mut::visit_trait_bound_mut(self, tb);
    }
    // `<T as Cnt>::X`.
    fn visit_type_path_mut(&mut self, tp: &mut TypePath) {
        if tp.qself.as_ref().is_some_and(|q| q.position == 1) && tp.path.leading_colon.is_none() {
            let segment = &mut tp.path.segments[0];
            if let Some((_, original)) = self.0.iter().find(|(local, _)| *local == segment.ident) {
                segment.ident = original.clone();
            }
        }
        syn::visit_mut::visit_type_path_mut(self, tp);
    }
    fn visit_expr_mut(&mut self, _: &mut Expr) {}
}

/// `self::X` as `X`, unless a parameter of the impl is named `X`.
struct StripSelf<'a>(&'a HashSet<String>);

impl StripSelf<'_> {
    fn strip(&self, path: &mut Path) {
        if path.leading_colon.is_none()
            && path.segments.len() > 1
            && path.segments[0].ident == "self"
            && path.segments[0].arguments.is_none()
            && !self.0.contains(&path.segments[1].ident.to_string())
        {
            crate::names::strip_leading_self(path);
        }
    }
}

impl VisitMut for StripSelf<'_> {
    fn visit_type_path_mut(&mut self, tp: &mut TypePath) {
        if tp.qself.is_none() {
            self.strip(&mut tp.path);
        }
        syn::visit_mut::visit_type_path_mut(self, tp);
    }
    fn visit_trait_bound_mut(&mut self, tb: &mut TraitBound) {
        self.strip(&mut tb.path);
        syn::visit_mut::visit_trait_bound_mut(self, tb);
    }
    fn visit_expr_mut(&mut self, _: &mut Expr) {}
}

/// The type `Self` as `self.0`. `Self::Assoc` is left as written.
pub(crate) struct ReplaceSelf<'a>(pub(crate) &'a Type);

impl VisitMut for ReplaceSelf<'_> {
    fn visit_type_mut(&mut self, ty: &mut Type) {
        if matches!(ty, Type::Path(TypePath { qself: None, path }) if path.is_ident("Self")) {
            *ty = self.0.clone();
        } else {
            syn::visit_mut::visit_type_mut(self, ty);
        }
    }
    fn visit_expr_mut(&mut self, _: &mut Expr) {}
}

/// How the solver reads the parts of an impl: `self::X` is `X` (unless a parameter of the impl is
/// named `X`), and `Self` is the self type. Only the solver's copy is read so: the impl is emitted
/// with its own spelling, as `Self` may stand for a type that cannot be written in a `where`
/// clause (`&Foo`, with an elided lifetime).
pub(crate) struct Normalizer {
    params: HashSet<String>,
    self_ty: Type,
}

impl Normalizer {
    pub(crate) fn of(im: &ItemImpl) -> Self {
        let params = crate::generics_fmt::type_const_idents(&im.generics)
            .iter()
            .map(|i| i.to_string())
            .collect();
        let mut self_ty = (*im.self_ty).clone();
        StripSelf(&params).visit_type_mut(&mut self_ty);
        Normalizer { params, self_ty }
    }

    pub(crate) fn ty(&self, ty: &mut Type) {
        StripSelf(&self.params).visit_type_mut(ty);
        ReplaceSelf(&self.self_ty).visit_type_mut(ty);
    }

    /// A trait path: `self::Tr<Self>` is `Tr<X>`.
    pub(crate) fn path(&self, path: &mut Path) {
        StripSelf(&self.params).visit_path_mut(path);
        crate::names::strip_leading_self(path);
        ReplaceSelf(&self.self_ty).visit_path_mut(path);
    }
}

/// The prefix of the names that [`name_elided`] gives.
pub(crate) const ELIDED: &str = "__decycle_elided_";

/// `im` with the elided lifetimes of its header named, and declared: `impl Tr for &Foo` is
/// `impl<'__decycle_elided_0> Tr for &'__decycle_elided_0 Foo`, which is the same impl. A bound of
/// the impl may then be written elsewhere, where the match gives the lifetime a value.
pub(crate) fn name_elided(im: &ItemImpl) -> ItemImpl {
    struct Namer(Vec<Lifetime>);
    impl Namer {
        fn fresh(&mut self, span: Span) -> Lifetime {
            let lifetime = Lifetime::new(&format!("'{}{}", ELIDED, self.0.len()), span);
            self.0.push(lifetime.clone());
            lifetime
        }
    }
    impl VisitMut for Namer {
        fn visit_type_reference_mut(&mut self, r: &mut TypeReference) {
            if r.lifetime.is_none() {
                r.lifetime = Some(self.fresh(r.and_token.span));
            }
            syn::visit_mut::visit_type_reference_mut(self, r);
        }
        fn visit_lifetime_mut(&mut self, l: &mut Lifetime) {
            if l.ident == "_" {
                *l = self.fresh(l.ident.span());
            }
        }
        // Elided there, a lifetime is the type's own, not the impl's.
        fn visit_type_bare_fn_mut(&mut self, _: &mut TypeBareFn) {}
        fn visit_parenthesized_generic_arguments_mut(
            &mut self,
            _: &mut ParenthesizedGenericArguments,
        ) {
        }
        fn visit_expr_mut(&mut self, _: &mut Expr) {}
    }
    let mut im = im.clone();
    let mut namer = Namer(Vec::new());
    namer.visit_type_mut(&mut im.self_ty);
    if let Some((_, path, _)) = &mut im.trait_ {
        namer.visit_path_mut(path);
    }
    if !namer.0.is_empty() {
        // After the lifetimes the impl declares, before its other parameters.
        let at = im
            .generics
            .params
            .iter()
            .take_while(|p| matches!(p, GenericParam::Lifetime(_)))
            .count();
        let mut params: Vec<GenericParam> = std::mem::take(&mut im.generics.params)
            .into_iter()
            .collect();
        for (i, lifetime) in namer.0.into_iter().enumerate() {
            params.insert(at + i, GenericParam::Lifetime(LifetimeParam::new(lifetime)));
        }
        im.generics.params = params.into_iter().collect();
        if im.generics.lt_token.is_none() {
            im.generics.lt_token = Some(Default::default());
            im.generics.gt_token = Some(Default::default());
        }
    }
    im
}

/// Whether the header `self_ty: trait_path` has an elided lifetime (`&Foo`, `Sub<'_>`): the impl
/// is generic over it, though it declares no parameter.
pub(crate) fn has_elided(self_ty: &Type, trait_path: &Path) -> bool {
    let header: ItemImpl = parse_quote!(impl #trait_path for #self_ty {});
    !name_elided(&header).generics.params.is_empty()
}

/// `im` as the solver reads it ([`Normalizer`]).
pub(crate) fn normalized(im: &ItemImpl) -> ItemImpl {
    let normalizer = Normalizer::of(im);
    let mut im = im.clone();
    *im.self_ty = normalizer.self_ty.clone();
    StripSelf(&normalizer.params).visit_generics_mut(&mut im.generics);
    ReplaceSelf(&normalizer.self_ty).visit_generics_mut(&mut im.generics);
    if let Some((_, path, _)) = &mut im.trait_ {
        normalizer.path(path);
    }
    im
}

/// `im` as it is announced for the modules reading it: `self::X` is `X`, as in [`normalized`],
/// but `Self` is kept. The self type is named in another way where the impl is read, and the
/// module reading it puts in the type as its bound names it.
fn announced_form(im: &ItemImpl) -> ItemImpl {
    let normalizer = Normalizer::of(im);
    let mut im = im.clone();
    *im.self_ty = normalizer.self_ty.clone();
    StripSelf(&normalizer.params).visit_generics_mut(&mut im.generics);
    if let Some((_, path, _)) = &mut im.trait_ {
        StripSelf(&normalizer.params).visit_path_mut(path);
        crate::names::strip_leading_self(path);
    }
    im
}

/// `im` for the fallback emitted with an error: without its bounds on the traits `working`, except
/// those on a type parameter of the impl, which its body relies on. On a cycle, each of the bounds
/// dropped would be an `E0275` of its own. Without them the impls hold, which is all the bodies
/// need, and the error stays alone.
fn quiet(im: &ItemImpl, working: &HashSet<Ident>) -> ItemImpl {
    let mut im = im.clone();
    let params = crate::names::type_param_idents(&im.generics);
    if let Some(wc) = &mut im.generics.where_clause {
        let preds = std::mem::take(&mut wc.predicates);
        for mut pred in preds {
            if let WherePredicate::Type(pt) = &mut pred {
                let on_param = matches!(&pt.bounded_ty, Type::Path(TypePath { qself: None, path })
                    if path.get_ident().is_some_and(|i| params.contains(i)));
                if !on_param {
                    pt.bounds = std::mem::take(&mut pt.bounds)
                        .into_iter()
                        .filter(|bound| {
                            !matches!(bound, TypeParamBound::Trait(TraitBound { path, .. })
                                if path.segments.last().is_some_and(|seg| working.contains(&seg.ident)))
                        })
                        .collect();
                    if pt.bounds.is_empty() {
                        continue;
                    }
                }
            }
            wc.predicates.push(pred);
        }
        if wc.predicates.is_empty() {
            im.generics.where_clause = None;
        }
    }
    im
}

/// The expansion of `module`. With `dummy`, it installs the fallback that an error emits, which
/// needs a `#[proc_macro_error]` entry point (the unit tests have none).
fn process(
    mut module: ItemMod,
    module_path: Option<&Path>,
    decycle: &Path,
    dummy: bool,
) -> TokenStream {
    let scope = module_path.map(|path| crate::module_path::ModuleScope::new(path, &module));
    let path_check = scope.as_ref().map(|scope| scope.path_check());
    let decycle_crate = decycle.segments.first().map_or_else(
        || Ident::new("decycle", Span::call_site()),
        |s| s.ident.clone(),
    );
    if let Some((_, items)) = &module.content {
        let working = marked_names(items, &decycle_crate);
        if items.iter().any(|item| is_conditional(item, &working)) {
            return eval_cfg_impls(&module, module_path, decycle, &working);
        }
    }
    let Some((_, contents)) = module.content.as_mut() else {
        abort!(Span::call_site(), "#[decycle] requires an inline module")
    };
    let mut traits = Vec::new();
    let mut uses = Vec::new();
    // The names that a `#[decycle] use` gives with `as`, and the names they stand for.
    let mut aliases = Vec::new();
    for marked in crate::markers::take_marked(contents, &decycle_crate) {
        match marked {
            crate::markers::Marked::Trait(item_trait) => traits.push(item_trait.clone()),
            crate::markers::Marked::Use(item_use, names) => {
                for leaf in crate::names::use_leaves(&item_use.tree) {
                    if let crate::names::UseLeaf::Rename { original, local } = leaf {
                        aliases.push((local.clone(), original.clone()));
                    }
                }
                item_use.attrs.push(parse_quote!(#[allow(unused_imports)]));
                uses.extend(names);
            }
        }
    }
    for item in contents.iter() {
        if let Item::Mod(item_mod) = item {
            crate::markers::check_submodule(item_mod, &decycle_crate);
        }
    }
    if traits.is_empty() && uses.is_empty() {
        abort!(Span::call_site(), crate::NO_DECYCLE_TRAITS_MSG)
    }
    let names = announced::AnnounceNames::new(contents);
    let working: HashSet<Ident> = traits
        .iter()
        .map(|t| t.ident.clone())
        .chain(uses.iter().cloned())
        .collect();
    let local_traits: Vec<LocalTrait> = traits
        .iter()
        .map(|t| LocalTrait {
            ident: t.ident.clone(),
            generics: t.generics.clone(),
            rules: names.rules(&t.attrs),
        })
        .collect();

    let mut impls = Vec::new();
    let mut others = Vec::new();
    for item in std::mem::take(contents) {
        match item {
            Item::Impl(im) if takes_part(&im, &working) => impls.push(im),
            other => others.push(other),
        }
    }
    // The announced types of the module carry their impls, for the modules that use them.
    for item in others.iter_mut() {
        let (attrs, ident) = match item {
            Item::Struct(ItemStruct { attrs, ident, .. })
            | Item::Enum(ItemEnum { attrs, ident, .. })
            | Item::Union(ItemUnion { attrs, ident, .. }) => (attrs, ident.clone()),
            _ => continue,
        };
        if !names.is_announced(attrs) {
            continue;
        }
        // A trait that a `#[decycle] use` renames is named by its own name, by which the modules
        // reading the impls know it.
        let own: Vec<ItemImpl> = impls
            .iter()
            .map(|im| {
                let mut im = announced_form(&name_elided(im));
                Unalias(&aliases).visit_item_impl_mut(&mut im);
                im
            })
            .filter(|im| crate::names::local_type_head_ident(&im.self_ty).as_ref() == Some(&ident))
            .map(|im| match &scope {
                Some(scope) => match scope.qualify_item(&Item::Impl(im)) {
                    Item::Impl(im) => im,
                    _ => unreachable!("qualifying keeps the kind of the item"),
                },
                None => im,
            })
            .collect();
        names.add_meta(attrs, &announced::impls_meta(&own));
    }
    // Read before the module's own names become `path::X`.
    let sized = solve::module_sized_types(&others);
    let others: Vec<Item> = others
        .iter()
        .map(|item| match &scope {
            Some(scope) => scope.qualify_item(item),
            None => item.clone(),
        })
        .collect();
    let (inner_attrs, outer_attrs): (Vec<_>, Vec<_>) = module
        .attrs
        .iter()
        .partition(|attr| matches!(attr.style, AttrStyle::Inner(_)));
    let emit = |solved: TokenStream| {
        quote! {
            #(#outer_attrs)*
            #{&module.vis} #{&module.unsafety} #{&module.mod_token} #{&module.ident} {
                #(#inner_attrs)*
                #(#others)*
                #path_check
                #solved
            }
        }
    };
    if dummy {
        proc_macro_error::set_dummy(emit(
            impls
                .iter()
                .map(|im| quiet(im, &working).into_token_stream())
                .collect(),
        ));
    }
    // Read the rules here, so that an error in them is reported once, by this expansion.
    let working_traits = working_traits(&local_traits);
    let solved = if uses.is_empty() {
        solve::solve(&working_traits, &[], &impls, &sized).unwrap_or_else(|failure| failure.abort())
    } else {
        let mut sized: Vec<&String> = sized.iter().collect();
        sized.sort();
        let state = State {
            traits: local_traits,
            impls,
            sized: sized
                .into_iter()
                .map(|name| Ident::new(name, Span::call_site()))
                .collect(),
        };
        crate::analysis::fetch_announced(
            uses.iter().map(crate::ident_to_path),
            parse_quote!(#decycle::__flatten_bounds),
            quote!(#state),
        )
    };
    emit(solved)
}

/// `decycle::__flatten_bounds`: the end of the announce chain that a `#[decycle(flatten_bounds)]`
/// module with `#[decycle] use` items starts. It receives the definitions of what they name, and
/// the module's state as REST, and emits the module's rewritten impls.
#[doc(hidden)]
pub fn callback(input: TokenStream) -> TokenStream {
    let input: announce::format::Input =
        syn::parse2(input).unwrap_or_else(|e| abort!(e.span(), "{}", e));
    let state: State = input
        .rest_as()
        .unwrap_or_else(|e| abort!(e.span(), "{}", e));
    // On an error, the impls without the bounds that could overflow, so that the error stays
    // alone.
    let names: HashSet<Ident> = state
        .traits
        .iter()
        .map(|t| t.ident.clone())
        .chain(
            input
                .entries
                .iter()
                .filter_map(|entry| entry.key.path().segments.last().map(|s| s.ident.clone())),
        )
        .collect();
    let quieted = state.impls.iter().map(|im| quiet(im, &names));
    proc_macro_error::set_dummy(quote!(#(#quieted)*));
    let own = working_traits(&state.traits);
    let announced = crate::analysis::read_input(&input, own).unwrap_or_else(|f| f.abort());
    let sized = state.sized.iter().map(|i| i.to_string()).collect();
    solve::solve(&announced.traits, &announced.types, &state.impls, &sized)
        .unwrap_or_else(|failure| failure.abort())
}
