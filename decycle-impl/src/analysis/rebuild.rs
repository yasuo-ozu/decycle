//! Spelling a module from a [`Graph`] for the engines: the shared first step of both
//! `process_module_with_graph`s.
//!
//! The engines read a cycle from how the module spells it: a bare trait and a bare type are part of
//! it, a path is not. `rebuild` writes the impl of each `in_module = true` node in that spelling
//! from the graph alone. It reads the impl headers, to find each node's impl, but never an impl's
//! own where clause.

use super::items::{node_header, Graph, ObligationNode, PathKey, SelfIs};
use crate::written::written;
use proc_macro2::{Group, Ident, Span, TokenStream, TokenTree};
use std::collections::{HashMap, HashSet};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use syn::visit_mut::VisitMut;
use syn::{
    GenericParam, Item, ItemMod, Path, PathArguments, PathSegment, PredicateType, Token,
    TraitBound, TraitBoundModifier, Type, TypeParamBound, TypePath, WhereClause, WherePredicate,
};
use template_quote::{quote, ToTokens};

/// `module` with the impl of each `in_module = true` node rewritten from `graph`:
/// - the header's trait is spelled bare (its last segment, arguments kept), and so is its self type
///   when it is one of the module's own types (see below). Each node type in their arguments is
///   respelled the same way, and a `Self` in the trait's arguments is written as the self type
///   (`impl Tr<Self> for Stmt` is `impl Tr<Stmt> for Stmt`), which the engines read there;
/// - the where clause is replaced by the node's where clause (its premises), and one bound for each
///   node it has an edge to, whatever that node's `in_module`. The bound is that node's
///   `ty: trait_path` as written, under its `binder` if it has one (`for<'r> Sub<'r>: Tr<A>`), with
///   the trait spelled bare, and each node type in it respelled as in a header. So a header and a
///   bound toward it spell a node type alike, wherever it is (`Wrap<Leaf>` in both, never
///   `Wrap<crate::m::Leaf>` in one). That holds in a bounded type that is not a path too:
///   `[Box<crate::m::Value<S>>; 2]` is written `[Box<Value<S>>; 2]`, and
///   `<crate::m::Wrap<Stmt> as Proj>::Y` is written `<Wrap<Stmt> as Proj>::Y`. Bounds are not
///   changed in any other way: no argument is put in or taken out. `analyze_items` holds a bound
///   with its impl's type in place of `Self`, so it is written so: `Box<Self>: Tr` in
///   `impl Tr for List` is written `Box<List>: Tr`, which the ranked engine takes (it overflows on
///   `Box<Self>: Tr`).
///
/// A node type is spelled bare only where its last segment names it in the module: when it is
/// written bare or `self::X`, or through a module of this module's name to a type the module
/// declares (a struct, enum, union or type alias): `crate::ast::Expr<S>` in a `mod ast` with its
/// own `Expr`. Whether that module is this one cannot be seen from inside it, so it is taken on
/// trust. Any other path is left as written, in the header and in every bound:
/// `crate::other::Leaf` stays `crate::other::Leaf`, also when the module has a `Leaf` of its own,
/// which `Leaf` would name. The engines read a type spelled by path as no cycle member, so its impl
/// is emitted as written (an opt-out). Off a cycle that is what it means. A wrapper on a cycle
/// (`impl<T: Tr> Tr for ::std::boxed::Box<T>`) works as one outside the module does. An impl for
/// another module's type that the cycle goes through (`crate::other::Leaf: Tr` leading back to
/// it) fails with `E0275`, as in a plain module. A bare spelling that would name a type parameter
/// of the impl it is written into is an error.
///
/// A node trait is spelled by its last segment. That name must be routed in the module
/// (`#[decycle] trait` or `#[decycle] use`), and must be that trait: the module's own
/// `#[decycle] trait` when the path names the module's own item (bare, `self::Tr`, or
/// `crate::ast::Tr` in `mod ast`), or a `#[decycle] use` of the same path (`::syan::Parse` for
/// `#[decycle] use ::syan::Parse;`). A `#[decycle] use` under another name, such as a trampoline
/// announced with `macro_name` (`#[decycle] use ::syan::__tramp_Parse as Parse;`), is taken for
/// any trait with that last segment, spelled by its own path or by a re-export: which trait the
/// trampoline leads to cannot be seen from the module. That holds unless the module declares a
/// trait of that name itself (`#[decycle]` or not), which the name then means. Otherwise it is an
/// error.
///
/// For an edge to an `in_module = false` node, the bound is the node as the graph holds it. For an
/// edge to an `in_module = true` node, it is that impl's self type and trait. Each bound is
/// located in the impl it is written into, at its `where` (its self type when it has none), so a
/// diagnostic about it points there, not at the impl whose header it was copied from. Only the
/// location moves: names in it resolve as before.
/// [`analyze_items`](super::analyze_items) makes such an edge only for a bound spelled as that self
/// type and trait, token for token, so the bound comes out as written. A caller who builds a graph
/// by hand should add an edge to an `in_module = true` node only for such a bound, too. The self
/// type and trait are written as they are, and a parameter of the impl in them (`T` in
/// `impl<T> Tr for List<T>`) means nothing in another impl.
///
/// An impl is the impl of an `in_module = true` node when its whole header (generic parameters,
/// self type and trait) is the node's, token for token. Only nodes with `in_module = true` are
/// matched: a node with `in_module = false` can have the same header. Impls with one header (one
/// per `#[cfg]`, say) take the nodes of that header in order, the order in which `analyze_items`
/// makes them; when there is one node, each such impl takes it. Other items are left as written.
///
/// An error if a node has an empty self type or trait, or if, among the nodes with
/// `in_module = true`, one has a self type that is not a path, two or more have one whole header
/// but the module has another number of impls with it, two types spelled bare or two traits have
/// the same last segment (they would be spelled alike), or a trait is not the trait its last
/// segment names in the module.
pub(crate) fn rebuild(mut module: ItemMod, graph: &Graph, decycle: &Path) -> syn::Result<ItemMod> {
    let (nodes, edges) = crate::graph::decompose(graph);

    for (i, node) in nodes.iter().enumerate() {
        let empty = if is_empty_type(&node.ty) {
            Some("self type")
        } else if node.trait_path.segments.is_empty() {
            Some("trait")
        } else {
            None
        };
        if let Some(what) = empty {
            return Err(syn::Error::new(
                Span::call_site(),
                format!(
                    "decycle: node {i} of the graph has an empty {what}; every node needs a self \
                     type and a trait"
                ),
            ));
        }
        if node.in_module && path_of(&node.ty).is_none() {
            return Err(syn::Error::new(
                node.ty.span(),
                format!(
                    "decycle: node {i} of the graph has `in_module = true` and the self type `{}`, \
                     which is not a path; an impl of the module is a node only when its self type \
                     is a path",
                    written(&node.ty)
                ),
            ));
        }
    }
    // Each `in_module = true` node, with the path of its self type.
    let impls = || {
        nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.in_module)
            .map(|(i, n)| (i, n, path_of(&n.ty).expect("checked above")))
    };

    let scope = Scope::of(&module, decycle);
    // The `in_module = true` nodes of each whole header, in order, and the headers in the order of
    // their first node.
    let mut by_header: HashMap<String, Vec<usize>> = HashMap::new();
    let mut headers: Vec<String> = Vec::new();
    // The type of each `in_module = true` node that is spelled bare here: its last segment.
    let mut bare_types: HashMap<PathKey, Ident> = HashMap::new();
    let mut by_name: HashMap<String, &PathKey> = HashMap::new();
    let mut traits_by_name: HashMap<String, &PathKey> = HashMap::new();
    for (i, node, self_path) in impls() {
        let header = header_key(&node.generics.params, self_path, &node.trait_path);
        let nodes_of = by_header.entry(header.clone()).or_default();
        if nodes_of.is_empty() {
            headers.push(header);
        }
        nodes_of.push(i);
        let (ty, trait_path) = (
            PathKey::from_ref(self_path),
            PathKey::from_ref(&node.trait_path),
        );
        if let Some(ident) = scope.bare_type(self_path) {
            if let Some(other) = by_name.insert(ident.to_string(), ty) {
                if other != ty {
                    return Err(syn::Error::new(
                        node.ty.span(),
                        format!(
                            "decycle: the graph has two node types named `{ident}`, `{other}` \
                             and `{ty}`; process_module_with_graph spells both `{ident}` in this \
                             module, so these must differ"
                        ),
                    ));
                }
            }
            bare_types.insert(ty.clone(), ident.clone());
        }
        let trait_ident = last_ident(&node.trait_path);
        if let Some(other) = traits_by_name.insert(trait_ident.to_string(), trait_path) {
            if other != trait_path {
                return Err(syn::Error::new(
                    node.trait_path.span(),
                    format!(
                        "decycle: the graph has two node traits named `{trait_ident}`, `{other}` \
                         and `{trait_path}`; process_module_with_graph spells a node's trait by \
                         its last segment, so these must differ"
                    ),
                ));
            }
        }
    }
    for (_, node, _) in impls() {
        scope.check_trait(&node.trait_path)?;
    }

    let Some((_, items)) = module.content.as_mut() else {
        return Ok(module);
    };

    // The impl of each `in_module = true` node, by its whole header. The impls of one header
    // (`#[cfg]` alternatives) take its nodes in order, or all take its one node.
    let mut impls_by_header: HashMap<String, Vec<usize>> = HashMap::new();
    for (k, item) in items.iter().enumerate() {
        let Item::Impl(im) = item else { continue };
        let Some((trait_path, self_path)) = node_header(im) else {
            continue;
        };
        let header = header_key(&im.generics.params, &self_path, &trait_path);
        if by_header.contains_key(&header) {
            impls_by_header.entry(header).or_default().push(k);
        }
    }
    let mut matched: Vec<(usize, usize)> = Vec::new();
    for header in &headers {
        let nodes_of = &by_header[header];
        let impls_of = impls_by_header.get(header).map_or(&[][..], Vec::as_slice);
        match nodes_of[..] {
            [n] => matched.extend(impls_of.iter().map(|&k| (k, n))),
            _ if nodes_of.len() == impls_of.len() => {
                matched.extend(impls_of.iter().copied().zip(nodes_of.iter().copied()))
            }
            _ => {
                let node = &nodes[nodes_of[1]];
                let self_path = path_of(&node.ty).expect("checked above");
                return Err(syn::Error::new(
                    node.ty.span(),
                    format!(
                        "decycle: the graph has {} nodes with `in_module = true` and the header \
                         `{}`, but the module has {} impls with it; the nodes of one header are \
                         matched to its impls in order, so there must be as many of each",
                        nodes_of.len(),
                        header_written(&node.generics.params, self_path, &node.trait_path),
                        impls_of.len()
                    ),
                ));
            }
        }
    }
    matched.sort_unstable();

    for (k, n) in matched {
        let Item::Impl(im) = &mut items[k] else {
            unreachable!("matched only impls")
        };
        let mut respell = Respell::new(&bare_types, &im.generics);
        // Where this impl's bounds are located: at its `where`, or its self type. A bound toward
        // an `in_module = true` node is that impl's header, its tokens and their locations too,
        // so a diagnostic about the bound would point at that other impl.
        let where_token = im.generics.where_clause.as_ref().map(|w| w.where_token);
        let here = where_token.map_or_else(|| im.self_ty.span(), |w| w.span);
        let (_, self_path) = node_header(im).expect("matched only node headers");
        let mut self_path = Type::Path(TypePath {
            qself: None,
            path: self_path,
        });
        respell.visit_type_mut(&mut self_path);
        let Type::Path(TypePath {
            path: self_path, ..
        }) = self_path
        else {
            unreachable!("a path type is respelled to a path type")
        };
        let (_, trait_path, _) = im.trait_.as_mut().expect("matched only trait impls");
        *trait_path = respell.trait_path(trait_path);
        // `Self` in the trait's arguments is written as the self type, which the engines read
        // there and `Self` they do not: `impl Tr<Self> for Stmt` is `impl Tr<Stmt> for Stmt`.
        SelfIs::written(&self_path).visit_path_mut(trait_path);
        *im.self_ty = Type::Path(TypePath {
            qself: None,
            path: self_path,
        });

        let mut predicates: Vec<WherePredicate> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let bounds: Vec<WherePredicate> = edges
            .iter()
            .filter(|(from, _, ())| *from == n)
            .map(|(_, to, ())| located_at(&respell.bound(&nodes[*to]), here))
            .collect();
        respell.done()?;
        let premises = nodes[n].generics.where_clause.iter();
        let premises = premises.flat_map(|w| w.predicates.iter().cloned());
        for pred in premises.chain(bounds) {
            if seen.insert(pred.to_token_stream().to_string()) {
                predicates.push(pred);
            }
        }
        im.generics.where_clause = (!predicates.is_empty()).then(|| WhereClause {
            where_token: where_token.unwrap_or_default(),
            predicates: predicates.into_iter().collect(),
        });
    }
    Ok(module)
}

/// `pred` with each token located at `here`, its name resolution kept (`Span::located_at`): a
/// diagnostic about it points at `here`, and `$crate` or a macro's hygiene still resolve as before.
fn located_at(pred: &WherePredicate, here: Span) -> WherePredicate {
    fn relocate(stream: TokenStream, here: Span) -> TokenStream {
        stream
            .into_iter()
            .map(|tt| match tt {
                TokenTree::Group(group) => {
                    let mut moved = Group::new(group.delimiter(), relocate(group.stream(), here));
                    moved.set_span(group.span().located_at(here));
                    TokenTree::Group(moved)
                }
                mut tt => {
                    tt.set_span(tt.span().located_at(here));
                    tt
                }
            })
            .collect()
    }
    syn::parse2(relocate(pred.to_token_stream(), here))
        .expect("a where predicate parses again after its tokens are moved")
}

/// What names mean in the module, as far as the rebuild needs: its name, the types and traits it
/// declares, and the traits it routes.
struct Scope {
    ident: Ident,
    /// The idents of the module's own structs, enums, unions and type aliases.
    types: HashSet<Ident>,
    /// The idents of the module's own traits, `#[decycle]` or not.
    traits: HashSet<Ident>,
    /// How each name a routed trait has here is routed.
    routes: HashMap<Ident, Route>,
}

/// How a trait is routed by a name in the module.
enum Route {
    /// The module's own `#[decycle] trait`.
    Own,
    /// A `#[decycle] use` under the name of what it uses, with the path it binds the name to
    /// (`crate::outer::Tr` for `#[decycle] use crate::outer::Tr;`).
    Use(Path),
    /// A `#[decycle] use` under another name (`#[decycle] use crate::outer::__tramp_Tr as Tr;`): a
    /// trampoline announced with `macro_name`, or an alias. Which trait it leads to cannot be seen
    /// from the module, through re-exports.
    Rename,
}

impl Scope {
    fn of(module: &ItemMod, decycle: &Path) -> Self {
        let decycle_crate = decycle.segments.first().map(|s| &s.ident);
        let marked = |attrs: &[syn::Attribute]| {
            attrs
                .iter()
                .any(|a| crate::names_decycle_attribute(a, decycle_crate))
        };
        let mut scope = Scope {
            ident: module.ident.clone(),
            types: HashSet::new(),
            traits: HashSet::new(),
            routes: HashMap::new(),
        };
        for item in module.content.iter().flat_map(|(_, items)| items) {
            match item {
                Item::Struct(syn::ItemStruct { ident, .. })
                | Item::Enum(syn::ItemEnum { ident, .. })
                | Item::Union(syn::ItemUnion { ident, .. })
                | Item::Type(syn::ItemType { ident, .. }) => {
                    scope.types.insert(ident.clone());
                }
                Item::Trait(t) => {
                    scope.traits.insert(t.ident.clone());
                    if marked(&t.attrs) {
                        scope.routes.insert(t.ident.clone(), Route::Own);
                    }
                }
                Item::Use(u) if marked(&u.attrs) => {
                    for (local, path) in use_bindings(u) {
                        let route = if local == *last_ident(&path) {
                            Route::Use(path)
                        } else {
                            Route::Rename
                        };
                        scope.routes.insert(local, route);
                    }
                }
                _ => {}
            }
        }
        scope
    }

    /// Whether `path` names what its last segment alone names in the module: it is that segment
    /// (`X`), `self::X`, or it goes through a module named as this one to its last segment
    /// (`crate::ast::X` in `mod ast`), and `own(X)`: `X` is declared here. Whether that module is
    /// really this one cannot be known from inside it, so this is taken on trust.
    fn names_own(&self, path: &Path, own: impl Fn(&Ident) -> bool) -> bool {
        let segments: Vec<&Ident> = path.segments.iter().map(|s| &s.ident).collect();
        if path.leading_colon.is_some() {
            return false;
        }
        match segments[..] {
            [_] => true,
            [first, _] => first == "self",
            [first, .., parent, last] => first != "self" && *parent == self.ident && own(last),
            [] => false,
        }
    }

    /// The bare ident the node type `path` is spelled by in the module, when its last segment alone
    /// names it there (see `names_own`); `None` when it must stay as written.
    fn bare_type<'p>(&self, path: &'p Path) -> Option<&'p Ident> {
        self.names_own(path, |ident| self.types.contains(ident))
            .then(|| last_ident(path))
    }

    /// Whether the node trait `path` is routed here by its last segment, and that name is it: the
    /// module's own `#[decycle] trait` when `path` names the module's own item, a `#[decycle] use`
    /// of the same path, or a `#[decycle] use` under another name (a trampoline) in a module that
    /// declares no trait of that name.
    fn check_trait(&self, path: &Path) -> syn::Result<()> {
        let name = last_ident(path);
        let Some(route) = self.routes.get(name) else {
            let mut bare = path.clone();
            if let Some(last) = bare.segments.last_mut() {
                last.arguments = PathArguments::None;
            }
            return Err(syn::Error::new(
                path.span(),
                format!(
                    "decycle: the trait `{}` of the graph is not routed in this module by its last \
                     segment; add `#[decycle] use {};` (or mark the module's trait `#[decycle]`)",
                    PathKey::from_ref(path),
                    written(&bare)
                ),
            ));
        };
        if self.names_own(path, |_| true) {
            return Ok(());
        }
        let advice = match route {
            Route::Use(used) if PathKey::from_ref(used) == PathKey::from_ref(path) => return Ok(()),
            // Where a trampoline leads cannot be seen from here, so it is trusted, unless the
            // module declares a trait of this name: the name means that trait.
            Route::Rename if !self.traits.contains(name) => return Ok(()),
            Route::Use(used) => {
                let used = PathKey::from_ref(used);
                format!(
                    "`{used}`; if the impls mean that trait, spell it `{used}`, or else route the \
                     trampoline of `{}` as `{name}` instead \
                     (`#[decycle] use path::to::trampoline as {name};`)",
                    PathKey::from_ref(path)
                )
            }
            Route::Own | Route::Rename => format!(
                "the module's own trait; if the impls mean that trait, spell it `{name}`, or else \
                 give the module's trait another name"
            ),
        };
        Err(syn::Error::new(
            path.span(),
            format!(
                "decycle: the trait `{}` of the graph would be spelled `{name}` in this module, \
                 but `{name}` here is {advice}",
                PathKey::from_ref(path)
            ),
        ))
    }
}

/// The names a `use` binds, each with the path it binds it to: `use crate::m::{Tr, Other as O};`
/// binds `Tr` to `crate::m::Tr` and `O` to `crate::m::Other`. A glob binds none.
fn use_bindings(item: &syn::ItemUse) -> Vec<(Ident, Path)> {
    fn walk(tree: &syn::UseTree, prefix: &mut Vec<Ident>, out: &mut Vec<(Ident, Vec<Ident>)>) {
        match tree {
            syn::UseTree::Path(p) => {
                prefix.push(p.ident.clone());
                walk(&p.tree, prefix, out);
                prefix.pop();
            }
            // `use m::{self}` binds `m`.
            syn::UseTree::Name(n) if n.ident == "self" => {
                if let Some(last) = prefix.last() {
                    out.push((last.clone(), prefix.clone()));
                }
            }
            syn::UseTree::Name(n) => {
                let mut path = prefix.clone();
                path.push(n.ident.clone());
                out.push((n.ident.clone(), path));
            }
            syn::UseTree::Rename(r) => {
                let mut path = prefix.clone();
                path.push(r.ident.clone());
                out.push((r.rename.clone(), path));
            }
            syn::UseTree::Glob(_) => {}
            syn::UseTree::Group(g) => g.items.iter().for_each(|t| walk(t, prefix, out)),
        }
    }
    let mut out = Vec::new();
    walk(&item.tree, &mut Vec::new(), &mut out);
    out.into_iter()
        .map(|(local, segments)| {
            let path = Path {
                leading_colon: item.leading_colon,
                segments: segments.into_iter().map(PathSegment::from).collect(),
            };
            (local, path)
        })
        .collect()
}

/// What `process_module_with_graph` gives when [`rebuild`] fails: the error, and `module` as given,
/// its `#[decycle]` markers taken. Without the module, each use of one of its items would add an
/// error of its own (`E0432`).
pub(crate) fn with_module_as_given(
    err: syn::Error,
    module: ItemMod,
    decycle: &Path,
) -> TokenStream {
    let err = err.to_compile_error();
    let module = crate::markers::without_markers(module, decycle);
    quote! { #err #module }
}

/// A whole header as one string: `impl < S , A > Parse < A > for Expr < S >`.
/// Two impls have one header when they have one string.
fn header_key(
    params: &Punctuated<GenericParam, Token![,]>,
    ty: &Path,
    trait_path: &Path,
) -> String {
    let params: Vec<String> = params
        .iter()
        .map(|param| param.to_token_stream().to_string())
        .collect();
    let params = if params.is_empty() {
        String::new()
    } else {
        format!("< {} > ", params.join(" , "))
    };
    format!(
        "impl {params}{} for {}",
        trait_path.to_token_stream(),
        ty.to_token_stream()
    )
}

/// A whole header as written, for a message: `impl<S, A> Parse<A> for Expr<S>`.
fn header_written(
    params: &Punctuated<GenericParam, Token![,]>,
    ty: &Path,
    trait_path: &Path,
) -> String {
    let params = (!params.is_empty()).then(|| quote!(<#params>));
    written(&quote!(impl #params #trait_path for #ty))
}

/// The path of `ty`, when it is a path type with no `<X as T>`: the only kind of self type an
/// `in_module = true` node has.
fn path_of(ty: &Type) -> Option<&Path> {
    match ty {
        Type::Path(TypePath { qself: None, path }) => Some(path),
        _ => None,
    }
}

/// Whether `ty` is empty: a path type with no segments, or no tokens at all.
fn is_empty_type(ty: &Type) -> bool {
    match ty {
        Type::Path(TypePath { path, .. }) => path.segments.is_empty(),
        ty => ty.to_token_stream().is_empty(),
    }
}

/// The ident of `path`'s last segment. `rebuild` has checked that every node's paths have one.
fn last_ident(path: &Path) -> &Ident {
    &path
        .segments
        .last()
        .expect("rebuild checks that a node's path has a segment")
        .ident
}

/// The node types of the module spelled bare where [`Scope::bare_type`] allows it, in the header of
/// one impl and the bounds written into it. A node type whose bare spelling would name a type
/// parameter of that impl is an error (`done`), not a guess.
struct Respell<'a> {
    bare_types: &'a HashMap<PathKey, Ident>,
    params: HashSet<Ident>,
    error: Option<syn::Error>,
}

impl<'a> Respell<'a> {
    fn new(bare_types: &'a HashMap<PathKey, Ident>, generics: &syn::Generics) -> Self {
        Respell {
            bare_types,
            params: crate::names::type_param_idents(generics),
            error: None,
        }
    }

    /// `path`'s last segment alone, with its arguments, node types in them respelled.
    fn trait_path(&mut self, path: &Path) -> Path {
        let mut path = Path::from(
            path.segments
                .last()
                .expect("rebuild checks that a node's path has a segment")
                .clone(),
        );
        self.visit_path_mut(&mut path);
        path
    }

    /// The bound an edge to `node` stands for, whatever its `in_module`: its `ty: trait_path` as
    /// written, under its `binder` (on the predicate), with the trait spelled bare and the node
    /// types in it respelled, wherever they are in `ty`.
    fn bound(&mut self, node: &ObligationNode) -> WherePredicate {
        let mut bounded = node.ty.clone();
        self.visit_type_mut(&mut bounded);
        WherePredicate::Type(PredicateType {
            lifetimes: node.binder.clone(),
            bounded_ty: bounded,
            colon_token: Default::default(),
            bounds: Punctuated::from_iter([TypeParamBound::Trait(TraitBound {
                paren_token: None,
                modifier: TraitBoundModifier::None,
                lifetimes: None,
                path: self.trait_path(&node.trait_path),
            })]),
        })
    }

    /// The first error met, if any.
    fn done(&mut self) -> syn::Result<()> {
        self.error.take().map_or(Ok(()), Err)
    }
}

impl VisitMut for Respell<'_> {
    fn visit_type_path_mut(&mut self, tp: &mut TypePath) {
        if tp.qself.is_none() && !tp.path.segments.is_empty() {
            if let Some(ident) = self.bare_types.get(PathKey::from_ref(&tp.path)) {
                let respelled = tp.path.segments.len() > 1;
                if respelled && self.params.contains(ident) && self.error.is_none() {
                    self.error = Some(syn::Error::new(
                        tp.path.span(),
                        format!(
                            "decycle: the node type `{}` would be spelled `{ident}` in this impl, \
                             which names its type parameter `{ident}`; rename the parameter",
                            PathKey::from_ref(&tp.path)
                        ),
                    ));
                }
                let args = tp.path.segments.last().map(|s| s.arguments.clone());
                tp.path = Path::from(PathSegment {
                    ident: ident.clone(),
                    arguments: args.unwrap_or(PathArguments::None),
                });
            }
        }
        syn::visit_mut::visit_type_path_mut(self, tp);
    }
}
