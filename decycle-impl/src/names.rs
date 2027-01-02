//! How a `#[decycle]` module names its own items, as both engines and `crate::analysis` read it.
//!
//! A cycle participant (a routed trait, or a type implementing one) is named by its bare name or
//! its no-op `self::` form. Any other path (`crate::m::Term`, `super::Term`, `::Term`) names the
//! item itself. That is the opt-out: such a path takes no part in the cycle.

use std::collections::HashSet;
use syn::visit::Visit;
use syn::{
    Generics, Ident, ItemTrait, Path, PathArguments, PredicateType, TraitBound, TraitItem,
    TraitItemFn, Type, TypeParamBound, TypePath, UseGlob, UseTree, WherePredicate,
};

/// Strip a leading `self` segment (`self::Trait::method` -> `Trait::method`), so a
/// `self::`-qualified name reads like the bare name. A leading `self` is always a no-op prefix.
pub(crate) fn strip_leading_self(path: &mut Path) {
    if path.leading_colon.is_none()
        && path.segments.len() > 1
        && path.segments[0].ident == "self"
        && matches!(path.segments[0].arguments, PathArguments::None)
    {
        path.segments = path.segments.iter().skip(1).cloned().collect();
    }
}

/// The ident `path` names a cycle participant by: its bare name (`Tr`) or `self::Tr`. Any other
/// path (`crate::m::Tr`, `super::Term`, `::Tr`) is the opt-out and gives `None`.
pub(crate) fn bare_ident(path: &Path) -> Option<&Ident> {
    if path.leading_colon.is_some() {
        return None;
    }
    let mut segments = path.segments.iter();
    let first = segments.next()?;
    match (segments.next(), segments.next()) {
        (None, _) => Some(&first.ident),
        (Some(second), None)
            if first.ident == "self" && matches!(first.arguments, PathArguments::None) =>
        {
            Some(&second.ident)
        }
        _ => None,
    }
}

/// Whether `bound` is a trait bound naming one of `routed` by its bare name.
pub(crate) fn is_routed_bound(bound: &TypeParamBound, routed: &HashSet<Ident>) -> bool {
    let TypeParamBound::Trait(TraitBound { path, .. }) = bound else {
        return false;
    };
    bare_ident(path).is_some_and(|ident| routed.contains(ident))
}

/// The head ident of a type, only when it is spelled as a module-local item: a bare name or its
/// `self::` form. `None` for a non-path type (`&Stmt`, `(A, B)`) or a `<T as Tr>::X` qself.
///
/// Use it to compare a head against the module's own idents. The last segment would confuse
/// `crate::other::B` with the local `B`.
pub(crate) fn local_type_head_ident(ty: &Type) -> Option<Ident> {
    match ty {
        Type::Path(TypePath { qself: None, path }) => bare_ident(path).cloned(),
        _ => None,
    }
}

/// Whether `path` names one of `names` as a module-local item (bare or `self::`).
pub(crate) fn path_names_local_ident(path: &Path, names: &HashSet<Ident>) -> bool {
    bare_ident(path).is_some_and(|ident| names.contains(ident))
}

/// Collects every path naming a participant (`is_participant`) by its bare name, outermost first.
/// Arguments of every path are visited too, so a member inside a foreign wrapper
/// (`crate::other::Wrap<Stmt>`) or inside another member (`Stmt<Expr>`) is found.
pub(crate) struct BareNamed<'p, 'ast> {
    is_participant: &'p dyn Fn(&Ident) -> bool,
    pub(crate) found: Vec<&'ast TypePath>,
}

impl<'p> BareNamed<'p, '_> {
    pub(crate) fn new(is_participant: &'p dyn Fn(&Ident) -> bool) -> Self {
        BareNamed {
            is_participant,
            found: Vec::new(),
        }
    }
}

impl<'ast> Visit<'ast> for BareNamed<'_, 'ast> {
    fn visit_type_path(&mut self, tp: &'ast TypePath) {
        if tp.qself.is_none() && bare_ident(&tp.path).is_some_and(|i| (self.is_participant)(i)) {
            self.found.push(tp);
        }
        syn::visit::visit_type_path(self, tp);
    }
}

/// The paths inside `ty` naming a participant, outermost first.
pub(crate) fn bare_named_in<'ast>(
    ty: &'ast Type,
    is_participant: &dyn Fn(&Ident) -> bool,
) -> Vec<&'ast TypePath> {
    let mut v = BareNamed::new(is_participant);
    v.visit_type(ty);
    v.found
}

/// Whether `ty` names one of `names` by its bare name anywhere inside it.
///
/// After the ranked engine's peel, a routed bound whose target contains a cycle member but is not
/// headed by one is a wrapper kept whole (`(B, Leaf): Loop`). It is an edge, like a bound on a
/// member.
pub(crate) fn names_bare(ty: &Type, names: &HashSet<Ident>) -> bool {
    !bare_named_in(ty, &|i| names.contains(i)).is_empty()
}

/// Whether `ty`, or any type inside it, satisfies `pred`.
pub(crate) fn type_has(ty: &Type, pred: &dyn Fn(&Type) -> bool) -> bool {
    struct Find<'p>(&'p dyn Fn(&Type) -> bool, bool);
    impl<'ast> Visit<'ast> for Find<'_> {
        fn visit_type(&mut self, ty: &'ast Type) {
            self.1 |= (self.0)(ty);
            syn::visit::visit_type(self, ty);
        }
    }
    let mut find = Find(pred, false);
    find.visit_type(ty);
    find.1
}

/// The predicates of `generics`' `where`-clause, in order.
pub(crate) fn where_predicates(generics: &Generics) -> impl Iterator<Item = &WherePredicate> {
    generics.where_clause.iter().flat_map(|wc| &wc.predicates)
}

/// The type predicates of `generics`' `where` clause (`T: Bound`, `for<'a> X<'a>: Bound`).
pub(crate) fn type_predicates(generics: &Generics) -> impl Iterator<Item = &PredicateType> {
    where_predicates(generics).filter_map(|pred| match pred {
        WherePredicate::Type(pt) => Some(pt),
        _ => None,
    })
}

/// The methods of `trait_`, in order.
pub(crate) fn trait_fns(trait_: &ItemTrait) -> impl Iterator<Item = &TraitItemFn> {
    trait_.items.iter().filter_map(|item| match item {
        TraitItem::Fn(tf) => Some(tf),
        _ => None,
    })
}

/// The idents of `generics`' type parameters. A bound on one targets the parameter, never a
/// participant it may shadow.
pub(crate) fn type_param_idents(generics: &Generics) -> HashSet<Ident> {
    generics.type_params().map(|t| t.ident.clone()).collect()
}

/// See through `(T)` and the invisible groups a macro-expanded type can be wrapped in.
pub(crate) fn strip_parens(ty: &Type) -> &Type {
    match ty {
        Type::Paren(p) => strip_parens(&p.elem),
        Type::Group(g) => strip_parens(&g.elem),
        other => other,
    }
}

/// Take the invisible groups and the parentheses off every type in the header of `im`: its self
/// type, its trait's arguments, and its generics, `where` clause included. The body is left as
/// written.
///
/// A `macro_rules!` fragment `$t:ty` reaches the macro as an invisible group (`Type::Group`). So
/// `where $t: Tr` with `$t = Pair<Item, Sep>` has a group for its type, and a pass that reads the
/// type's head, or matches it against an impl, would find none. Both engines call this first, so
/// every pass reads such a type as it reads the same tokens written out.
///
/// A group or parentheses around `dyn ..` or `impl ..` stay: there they may delimit a `+`
/// (`&(dyn A + Send)`). `strip_parens` sees through those where a pass reads the type.
///
/// Anywhere in the impl, body included, such a group behind `&` or a raw pointer becomes
/// parentheses. The engines emit the impl again, and rustc does not read an invisible group in a
/// proc macro's output as delimiting anything: from `&'static $t` with `$t = dyn Fn(u8) + Send`, it
/// would read `&'static dyn Fn(u8) + Send`, an ambiguous `+`.
pub(crate) fn ungroup_impl_header(im: &mut syn::ItemImpl) {
    struct Ungroup;
    struct ParenDyn;
    /// `ty`, a group around `dyn ..` or `impl ..`, as parentheses.
    fn parenthesized(ty: &mut Type) {
        if let Type::Group(g) = ty {
            if matches!(*g.elem, Type::TraitObject(_) | Type::ImplTrait(_)) {
                let elem = std::mem::replace(&mut *g.elem, Type::Verbatim(Default::default()));
                *ty = Type::Paren(syn::TypeParen {
                    paren_token: Default::default(),
                    elem: Box::new(elem),
                });
            }
        }
    }
    impl syn::visit_mut::VisitMut for ParenDyn {
        fn visit_type_reference_mut(&mut self, r: &mut syn::TypeReference) {
            syn::visit_mut::visit_type_reference_mut(self, r);
            parenthesized(&mut r.elem);
        }
        fn visit_type_ptr_mut(&mut self, p: &mut syn::TypePtr) {
            syn::visit_mut::visit_type_ptr_mut(self, p);
            parenthesized(&mut p.elem);
        }
    }
    impl syn::visit_mut::VisitMut for Ungroup {
        fn visit_type_mut(&mut self, ty: &mut Type) {
            loop {
                let elem = match ty {
                    Type::Group(g) => &mut g.elem,
                    Type::Paren(p) => &mut p.elem,
                    _ => break,
                };
                if matches!(**elem, Type::TraitObject(_) | Type::ImplTrait(_)) {
                    break;
                }
                let elem = std::mem::replace(&mut **elem, Type::Verbatim(Default::default()));
                *ty = elem;
            }
            syn::visit_mut::visit_type_mut(self, ty);
        }
        // An array length is an expression, which is not part of the header's types.
        fn visit_expr_mut(&mut self, _: &mut syn::Expr) {}
    }
    use syn::visit_mut::VisitMut;
    Ungroup.visit_type_mut(&mut im.self_ty);
    if let Some((_, path, _)) = &mut im.trait_ {
        Ungroup.visit_path_mut(path);
    }
    Ungroup.visit_generics_mut(&mut im.generics);
    ParenDyn.visit_item_impl_mut(im);
}

/// `tokens` as a user would write them (`<Stmt<S> as Tr<A>>::Error: Into<String>`), without the
/// token spacing, for an error message.
pub(crate) fn shown(tokens: &proc_macro2::TokenStream) -> String {
    shown_as(tokens, &|ident| ident.to_string())
}

/// `shown`, with each ident spelled as `name` gives it.
pub(crate) fn shown_as(tokens: &proc_macro2::TokenStream, name: &dyn Fn(&str) -> String) -> String {
    let mut out = String::new();
    render(tokens.clone(), name, &mut out, &mut Last::Start);
    out.trim_end().to_string()
}

fn render(
    tokens: proc_macro2::TokenStream,
    name: &dyn Fn(&str) -> String,
    out: &mut String,
    last: &mut Last,
) {
    use proc_macro2::{Delimiter, Spacing, TokenTree};
    for tt in tokens {
        match tt {
            TokenTree::Ident(i) => {
                if *last == Last::Word {
                    out.push(' ');
                }
                out.push_str(&name(&i.to_string()));
                *last = Last::Word;
            }
            TokenTree::Literal(l) => {
                if *last == Last::Word {
                    out.push(' ');
                }
                out.push_str(&l.to_string());
                *last = Last::Word;
            }
            TokenTree::Group(g) => {
                let (open, close) = match g.delimiter() {
                    Delimiter::Parenthesis => ("(", ")"),
                    Delimiter::Bracket => ("[", "]"),
                    Delimiter::Brace => ("{ ", " }"),
                    Delimiter::None => ("", ""),
                };
                out.push_str(open);
                *last = if open.is_empty() { *last } else { Last::Open };
                render(g.stream(), name, out, last);
                out.push_str(close);
                if !close.is_empty() {
                    *last = Last::Word;
                }
            }
            TokenTree::Punct(p) => {
                let c = p.as_char();
                let joint = p.spacing() == Spacing::Joint;
                match (c, *last) {
                    // The second `:` of `::`, or the `>` of `->`.
                    (':', Last::Colon) => {
                        out.push(':');
                        *last = Last::Open;
                    }
                    ('>', Last::Minus) => {
                        out.push_str("> ");
                        *last = Last::Spaced;
                    }
                    (':', _) if joint => {
                        out.push(':');
                        *last = Last::Colon;
                    }
                    ('-', _) if joint => {
                        if *last == Last::Word {
                            out.push(' ');
                        }
                        out.push('-');
                        *last = Last::Minus;
                    }
                    (':' | ',' | ';', _) => {
                        out.push(c);
                        out.push(' ');
                        *last = Last::Spaced;
                    }
                    ('+' | '=', _) => {
                        if *last == Last::Word {
                            out.push(' ');
                        }
                        out.push(c);
                        out.push(' ');
                        *last = Last::Spaced;
                    }
                    ('<', _) => {
                        out.push('<');
                        *last = Last::Open;
                    }
                    ('>', _) => {
                        out.push('>');
                        *last = Last::Word;
                    }
                    _ => {
                        if *last == Last::Word {
                            out.push(' ');
                        }
                        out.push(c);
                        *last = Last::Open;
                    }
                }
            }
        }
    }
}

/// What `render` printed last, for the spacing of what follows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Last {
    Start,
    /// An ident, literal, closing delimiter or `>`: a word follows after a space.
    Word,
    /// An opening delimiter, `<`, `::`, `&` or `'`: what follows is tight.
    Open,
    /// `, `, `: `, ` + ` and the like, already followed by a space.
    Spaced,
    /// The first `:` of `::`.
    Colon,
    /// The `-` of `->`.
    Minus,
}

/// One name a `use` tree binds: `use a::T;` binds `T`, `use a::T as R;` binds `R` (for `T`), and a
/// glob `use a::*;` binds no name of its own.
pub(crate) enum UseLeaf<'a> {
    Name(&'a Ident),
    Rename {
        original: &'a Ident,
        local: &'a Ident,
    },
    Glob(&'a UseGlob),
}

impl<'a> UseLeaf<'a> {
    /// The name the leaf binds in the module; none for a glob.
    pub(crate) fn local(&self) -> Option<&'a Ident> {
        match self {
            UseLeaf::Name(ident) | UseLeaf::Rename { local: ident, .. } => Some(ident),
            UseLeaf::Glob(_) => None,
        }
    }
}

/// The leaves of `tree`, in source order: what a `#[decycle] use` routes.
pub(crate) fn use_leaves(tree: &UseTree) -> Vec<UseLeaf<'_>> {
    fn walk<'a>(tree: &'a UseTree, out: &mut Vec<UseLeaf<'a>>) {
        match tree {
            UseTree::Path(p) => walk(&p.tree, out),
            UseTree::Name(n) => out.push(UseLeaf::Name(&n.ident)),
            UseTree::Rename(r) => out.push(UseLeaf::Rename {
                original: &r.ident,
                local: &r.rename,
            }),
            UseTree::Glob(g) => out.push(UseLeaf::Glob(g)),
            UseTree::Group(g) => g.items.iter().for_each(|t| walk(t, out)),
        }
    }
    let mut out = Vec::new();
    walk(tree, &mut out);
    out
}

/// The names `tree` binds, in source order. A glob binds none.
pub(crate) fn use_names(tree: &UseTree) -> impl Iterator<Item = &Ident> {
    use_leaves(tree).into_iter().filter_map(|leaf| leaf.local())
}
