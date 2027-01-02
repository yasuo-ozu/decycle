//! Fix two name-resolution problems caused by this crate's own nesting.
//!
//! `finalize` re-emits each adopted impl one or two modules below the user's module, and those
//! modules glob-import both enclosing scopes (`use super::*;` and `use super::super::*;`). So:
//!
//! 1. Ambiguity (E0659). A type defined in the processed module is reachable through both globs,
//!    so its bare name becomes ambiguous.
//! 2. Relative paths change meaning. After nesting, `super::Marker` points one or two levels too
//!    shallow.
//!
//! Both are fixed by resolving the name once, where the user wrote it, and binding it to an alias.
//! Cycle-head aliases are plain `use` items in the processed module. Lifted relative paths live in
//! a private `__DecycleRelMod_*` module and are named by a two-segment path. A lifted path can name
//! a trait (`Foreign: super::x::Tr`), and a flat `use` would bring that trait into scope for every
//! re-emitted body. Then a receiver implementing both it and its ranked twin would hit E0034.
//!
//! Alias names use the module's ident, not a random nonce, so diagnostics are stable.

use proc_macro2::{Group, Ident, Spacing, TokenStream, TokenTree};
use proc_macro_error::abort;
use std::collections::HashSet;
use syn::spanned::Spanned;
use syn::visit_mut::VisitMut;
use syn::{
    ExprPath, Generics, Item, ItemImpl, Macro, Path, PathArguments, PathSegment, QSelf, TraitBound,
    TypePath,
};
use template_quote::quote;

/// Rewrite `adopted` so no bare cycle-type name and no relative path reaches the nested modules.
/// Returns the `use` items that define the new aliases.
///
/// `local_cycle_heads` are the cycle types defined in this module. Only they can be ambiguous, and
/// only they can be bound by `use self::…`. A foreign type (`impl Tr for &str`) needs no alias.
pub(crate) fn defuse_nesting(
    adopted: &mut [ItemImpl],
    local_cycle_heads: &HashSet<Ident>,
    cyclic_traits: &HashSet<Ident>,
    module_ident: &Ident,
) -> Vec<Item> {
    let mut items = Vec::new();

    // (1) Bind each local cycle type to a name only this module introduces.
    let mut heads: Vec<&Ident> = local_cycle_heads.iter().collect();
    heads.sort_by_key(|i| i.to_string());
    let aliases: Vec<(String, String)> = heads
        .iter()
        .map(|head| {
            // `unraw`: `Ident::new` panics on the `#` of a raw identifier like `r#loop`.
            let name = format!(
                "__DecycleNat_{}_{}",
                crate::helper::unraw(head),
                crate::helper::unraw(module_ident)
            );
            let alias = Ident::new(&name, head.span());
            items.push(syn::parse_quote! {
                #[allow(non_camel_case_types, unused_imports)]
                use self::#head as #alias;
            });
            (head.to_string(), name)
        })
        .collect();
    for im in adopted.iter_mut() {
        AliasHeads {
            aliases: &aliases,
            shadowed: Vec::new(),
            qualified: false,
        }
        .visit_item_impl_mut(im);
    }

    // (2) Lift every `super::…` / `self::…` path to an alias resolved at this level. The aliases
    // live in a private module, so a lifted trait never enters method-resolution scope (E0034).
    let mut lifted: Vec<(Ident, Path)> = Vec::new();
    let rel_mod = Ident::new(
        &format!("__DecycleRelMod_{}", crate::helper::unraw(module_ident)),
        module_ident.span(),
    );
    for im in adopted.iter_mut() {
        LiftRelative {
            lifted: &mut lifted,
            cyclic_traits,
            module_ident,
            rel_mod: &rel_mod,
        }
        .visit_item_impl_mut(im);
    }
    if !lifted.is_empty() {
        let uses: Vec<Item> = lifted
            .iter()
            .map(|(alias, path)| {
                let deeper = one_module_deeper(path);
                syn::parse_quote! {
                    #[allow(non_camel_case_types, unused_imports)]
                    pub(super) use #deeper as #alias;
                }
            })
            .collect();
        items.push(syn::parse_quote! {
            #[allow(non_snake_case)]
            mod #rel_mod {
                #(#uses)*
            }
        });
    }

    items
}

/// `path`, re-spelled to resolve from one module further down (inside the alias module). A leading
/// `self` becomes `super`, and a leading `super` gains one more.
fn one_module_deeper(path: &Path) -> Path {
    let mut path = path.clone();
    let root = &mut path.segments[0].ident;
    let root_span = root.span();
    if *root == "self" {
        *root = Ident::new("super", root_span);
    } else {
        debug_assert_eq!(*root, "super");
        path.segments.insert(
            0,
            PathSegment {
                ident: Ident::new("super", root_span),
                arguments: PathArguments::None,
            },
        );
    }
    path
}

/// Re-spell the leading segment of any non-`::`-rooted path that names a local cycle type.
///
/// The new ident keeps the old ident's span, so diagnostics point at the user's line.
///
/// A generic parameter (of the impl, a method, or a nested fn) with a cycle-head name shadows it,
/// so paths headed by it are left alone. `shadowed` is a stack of the parameter names in scope.
///
/// `self::Stmt` names the same member as `Stmt`, so it becomes the alias too, whatever is in scope
/// (`self::` says which item). Lifted as a relative path instead, it would not read as the member
/// where a qualified call is told from a call on a premise (`<self::Stmt as Tr>::f` would leave
/// the cycle).
struct AliasHeads<'a> {
    aliases: &'a [(String, String)],
    shadowed: Vec<HashSet<String>>,
    /// Set for the path of a qualified path (`<X as Tr>::f`), whose segments `qself.position`
    /// counts, so it keeps them all.
    qualified: bool,
}

impl AliasHeads<'_> {
    fn generic_idents(generics: &Generics) -> HashSet<String> {
        crate::generics_fmt::type_const_idents(generics)
            .iter()
            .map(Ident::to_string)
            .collect()
    }

    fn is_shadowed(&self, name: &str) -> bool {
        self.shadowed.iter().any(|scope| scope.contains(name))
    }

    fn alias_for(&self, name: &str) -> Option<&str> {
        if self.is_shadowed(name) {
            return None;
        }
        self.aliases
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, a)| a.as_str())
    }
}

impl VisitMut for AliasHeads<'_> {
    fn visit_item_impl_mut(&mut self, im: &mut ItemImpl) {
        self.shadowed.push(Self::generic_idents(&im.generics));
        syn::visit_mut::visit_item_impl_mut(self, im);
        self.shadowed.pop();
    }

    fn visit_impl_item_fn_mut(&mut self, f: &mut syn::ImplItemFn) {
        self.shadowed.push(Self::generic_idents(&f.sig.generics));
        syn::visit_mut::visit_impl_item_fn_mut(self, f);
        self.shadowed.pop();
    }

    fn visit_item_fn_mut(&mut self, f: &mut syn::ItemFn) {
        // A nested `fn g<Stmt>()` inside a method body shadows too.
        self.shadowed.push(Self::generic_idents(&f.sig.generics));
        syn::visit_mut::visit_item_fn_mut(self, f);
        self.shadowed.pop();
    }

    fn visit_type_path_mut(&mut self, tp: &mut TypePath) {
        if let Some(qself) = &mut tp.qself {
            self.visit_qself_mut(qself);
            self.qualified = true;
            self.visit_path_mut(&mut tp.path);
        } else {
            syn::visit_mut::visit_type_path_mut(self, tp);
        }
    }

    fn visit_expr_path_mut(&mut self, ep: &mut ExprPath) {
        for attr in &mut ep.attrs {
            self.visit_attribute_mut(attr);
        }
        if let Some(qself) = &mut ep.qself {
            self.visit_qself_mut(qself);
            self.qualified = true;
        }
        self.visit_path_mut(&mut ep.path);
    }

    fn visit_path_mut(&mut self, path: &mut Path) {
        let qualified = std::mem::take(&mut self.qualified);
        if path.leading_colon.is_none() {
            let self_member = !qualified
                && path.segments.len() >= 2
                && path.segments[0].ident == "self"
                && path.segments[0].arguments.is_none();
            if self_member {
                let name = path.segments[1].ident.to_string();
                if let Some((_, alias)) = self.aliases.iter().find(|(n, _)| *n == name) {
                    let mut rest: Vec<PathSegment> =
                        path.segments.iter().skip(1).cloned().collect();
                    rest[0].ident = Ident::new(alias, rest[0].ident.span());
                    path.segments = rest.into_iter().collect();
                }
            } else if let Some(first) = path.segments.first_mut() {
                let name = first.ident.to_string();
                if let Some(alias) = self.alias_for(&name) {
                    first.ident = Ident::new(alias, first.ident.span());
                }
            }
        }
        syn::visit_mut::visit_path_mut(self, path);
    }

    /// `syn` does not enter macro tokens, so a name in `matches!(self, Stmt::Leaf)` would stay
    /// ambiguous (E0659). Rewriting any macro input is unsafe (`stringify!` reads idents as data),
    /// so only allowlisted std macros are rewritten. Others are left as written; at worst that
    /// gives a loud ambiguity error, never a silent change of meaning.
    fn visit_macro_mut(&mut self, mac: &mut Macro) {
        if macro_input_is_expression_code(&mac.path) {
            mac.tokens = self.rewrite_macro_tokens(std::mem::take(&mut mac.tokens));
        }
        syn::visit_mut::visit_macro_mut(self, mac);
    }
}

/// Std macros whose input is ordinary expression or pattern code. Macros that read idents as data
/// (`stringify!`, `concat_idents!`, `cfg!`, `env!`, `include!`) are left out. Format macros are
/// safe: the format string is a literal, which the rewrite does not touch.
const EXPRESSION_CODE_MACROS: &[&str] = &[
    "matches",
    "assert",
    "assert_eq",
    "assert_ne",
    "debug_assert",
    "debug_assert_eq",
    "debug_assert_ne",
    "panic",
    "unreachable",
    "todo",
    "unimplemented",
    "vec",
    "format",
    "format_args",
    "write",
    "writeln",
    "print",
    "println",
    "eprint",
    "eprintln",
    "dbg",
];

/// Is this an allowlisted std macro, by bare name or rooted at `std`, `core` or `alloc`? A user
/// macro with the same name is treated the same. That is rare, and never rewriting would break
/// the common `matches!` case.
fn macro_input_is_expression_code(path: &Path) -> bool {
    let Some(last) = path.segments.last() else {
        return false;
    };
    if !EXPRESSION_CODE_MACROS.contains(&last.ident.to_string().as_str()) {
        return false;
    }
    match path.segments.len() {
        1 => path.leading_colon.is_none(),
        2 => {
            let root = path.segments[0].ident.to_string();
            root == "std" || root == "core" || root == "alloc"
        }
        _ => false,
    }
}

impl AliasHeads<'_> {
    /// Rewrite cycle-head idents in an allowlisted macro's tokens, conservatively:
    ///
    /// - An ident after `:` (`Expr::Stmt`), `.` (field), `$` (macro var) or `'` (lifetime) is
    ///   kept.
    /// - An ident before a single `:` (`Stmt: 1`) is kept. `Stmt::…` is a path head and is
    ///   rewritten.
    /// - An ident before `!` is a nested macro name and is kept. Its arguments are rewritten only
    ///   if that macro is allowlisted too, so a nested `stringify!(Stmt)` stays as is.
    /// - Shadowing generic params block the rewrite, as outside macros.
    fn rewrite_macro_tokens(&self, tokens: TokenStream) -> TokenStream {
        let toks: Vec<TokenTree> = tokens.into_iter().collect();
        let mut out: Vec<TokenTree> = Vec::with_capacity(toks.len());
        let mut i = 0;
        while i < toks.len() {
            match &toks[i] {
                TokenTree::Ident(id) => {
                    let followed_by = toks.get(i + 1);
                    if matches!(followed_by, Some(TokenTree::Punct(p)) if p.as_char() == '!') {
                        // A nested macro call is `name ! <group>`. Require the group, since
                        // `a != b` also puts `!` after an ident.
                        if let Some(TokenTree::Group(g)) = toks.get(i + 2) {
                            out.push(toks[i].clone());
                            out.push(toks[i + 1].clone());
                            let nested_allowlisted =
                                EXPRESSION_CODE_MACROS.contains(&id.to_string().as_str());
                            if nested_allowlisted {
                                let mut ng = Group::new(
                                    g.delimiter(),
                                    self.rewrite_macro_tokens(g.stream()),
                                );
                                ng.set_span(g.span());
                                out.push(TokenTree::Group(ng));
                            } else {
                                out.push(toks[i + 2].clone());
                            }
                            i += 3;
                            continue;
                        }
                    }
                    let prev_blocks = matches!(
                        out.last(),
                        Some(TokenTree::Punct(p))
                            if matches!(p.as_char(), ':' | '.' | '$' | '\'')
                    );
                    let next_is_single_colon = matches!(
                        followed_by,
                        Some(TokenTree::Punct(p))
                            if p.as_char() == ':' && p.spacing() == Spacing::Alone
                    );
                    let name = id.to_string();
                    match self.alias_for(&name) {
                        Some(alias) if !prev_blocks && !next_is_single_colon => {
                            out.push(TokenTree::Ident(Ident::new(alias, id.span())));
                        }
                        _ => out.push(toks[i].clone()),
                    }
                }
                TokenTree::Group(g) => {
                    let mut ng = Group::new(g.delimiter(), self.rewrite_macro_tokens(g.stream()));
                    ng.set_span(g.span());
                    out.push(TokenTree::Group(ng));
                }
                other => out.push(other.clone()),
            }
            i += 1;
        }
        out.into_iter().collect()
    }
}

/// Replace a `super::…` / `self::…` path with `#rel_mod::#alias`, and record the original so the
/// caller can bind it. Generic arguments stay on the alias
/// (`super::Wrap<T>` becomes `__DecycleRelMod_m::Alias<T>`).
///
/// Two kinds of path are not lifted whole:
/// - Cycle edges: a bare or `self::` reference to a routed trait. That spelling is the ranked
///   engine's signal, and an alias would hide it. A longer path to the same trait
///   (`Foreign: super::x::Tr`) is the opt-out, an ordinary premise, so it is lifted.
/// - Qualified paths (`<B as self::Tr>::Assoc`). `qself.position` indexes into `segments`, so
///   the path cannot be collapsed. Only the trait part before `as` is lifted.
///
/// A path in value position (expression, struct literal, pattern) is lifted by its two-segment
/// prefix only. See `lift_value_path`.
struct LiftRelative<'a> {
    lifted: &'a mut Vec<(Ident, Path)>,
    cyclic_traits: &'a HashSet<Ident>,
    module_ident: &'a Ident,
    rel_mod: &'a Ident,
}

impl LiftRelative<'_> {
    /// Returns whether `path` was rewritten (to `#rel_mod::#alias`).
    fn lift(&mut self, path: &mut Path) -> bool {
        if path.leading_colon.is_some() || path.segments.len() < 2 {
            return false;
        }
        let root = path.segments[0].ident.to_string();
        if root != "super" && root != "self" {
            return false;
        }
        let mut bare = path.clone();
        let args = std::mem::replace(
            &mut bare.segments.last_mut().unwrap().arguments,
            PathArguments::None,
        );
        let key = quote!(#bare).to_string();
        let span = path.segments[0].ident.span();
        let alias = match self
            .lifted
            .iter()
            .find(|(_, p)| quote!(#p).to_string() == key)
        {
            // Use this site's span, as in `AliasHeads`.
            Some((a, _)) => Ident::new(&a.to_string(), span),
            None => {
                let a = Ident::new(
                    &format!(
                        "__DecycleRelPath_{}_{}",
                        self.lifted.len(),
                        crate::helper::unraw(self.module_ident)
                    ),
                    span,
                );
                self.lifted.push((a.clone(), bare));
                a
            }
        };
        *path = Path {
            leading_colon: None,
            segments: [
                PathSegment {
                    ident: Ident::new(&self.rel_mod.to_string(), span),
                    arguments: PathArguments::None,
                },
                PathSegment {
                    ident: alias,
                    arguments: args,
                },
            ]
            .into_iter()
            .collect(),
        };
        true
    }

    /// Is `path` a cycle-edge spelling: a routed trait's bare or `self::` name? Later rewrites must
    /// still see it. A longer path (`super::x::Tr`) names the original trait and is lifted.
    fn spells_cycle_edge(&self, path: &Path) -> bool {
        crate::names::path_names_local_ident(path, self.cyclic_traits)
    }

    /// Lift a path in value position: an expression, a struct literal, or a pattern.
    ///
    /// Only the two-segment prefix (`super::X` / `self::X`) is aliased; the rest stays. The full
    /// path may end in something `use` cannot import (`super::Type::CONST`), but the second
    /// segment always names an importable item.
    ///
    /// Without this, `super::helper()` in a re-emitted body would silently call a different
    /// `helper`.
    fn lift_value_path(&mut self, path: &mut Path) {
        if path.leading_colon.is_some() || path.segments.len() < 2 {
            return;
        }
        let root = path.segments[0].ident.to_string();
        if root != "super" && root != "self" {
            return;
        }
        let mut prefix = Path {
            leading_colon: None,
            segments: path.segments.iter().take(2).cloned().collect(),
        };
        // `self::Tr::f(..)` is a cycle-edge spelling; leave it.
        if self.spells_cycle_edge(&prefix) {
            return;
        }
        if !self.lift(&mut prefix) {
            return;
        }
        let tail = path.segments.iter().skip(2).cloned();
        path.segments = prefix.segments.into_iter().chain(tail).collect();
    }

    /// Lift the trait part of a qualified path: `<String as super::x::Tr>::f` becomes
    /// `<String as __DecycleRelMod_m::__DecycleRelPath_N_m>::f`, and `qself.position` is adjusted.
    fn lift_qself(&mut self, qself: &mut QSelf, path: &mut Path) {
        if qself.position < 2 || path.leading_colon.is_some() {
            return;
        }
        let mut trait_path = Path {
            leading_colon: None,
            segments: path.segments.iter().take(qself.position).cloned().collect(),
        };
        if self.spells_cycle_edge(&trait_path) {
            return;
        }
        if !self.lift(&mut trait_path) {
            // Not rooted at `super`/`self` (`crate::x::Tr`, `x::Tr`): left as written.
            return;
        }
        let tail = path.segments.iter().skip(qself.position).cloned();
        let position = trait_path.segments.len();
        path.segments = trait_path.segments.into_iter().chain(tail).collect();
        qself.position = position;
    }
}

impl VisitMut for LiftRelative<'_> {
    fn visit_type_path_mut(&mut self, tp: &mut TypePath) {
        // Depth-first, so an inner relative argument is lifted before its enclosing path.
        syn::visit_mut::visit_type_path_mut(self, tp);
        if let Some(qself) = &mut tp.qself {
            self.lift_qself(qself, &mut tp.path);
            return;
        }
        if self.spells_cycle_edge(&tp.path) {
            return;
        }
        self.lift(&mut tp.path);
    }

    fn visit_trait_bound_mut(&mut self, tb: &mut TraitBound) {
        syn::visit_mut::visit_trait_bound_mut(self, tb);
        if self.spells_cycle_edge(&tb.path) {
            return;
        }
        self.lift(&mut tb.path);
    }

    fn visit_expr_path_mut(&mut self, ep: &mut ExprPath) {
        syn::visit_mut::visit_expr_path_mut(self, ep);
        match &mut ep.qself {
            Some(qself) => self.lift_qself(qself, &mut ep.path),
            None => self.lift_value_path(&mut ep.path),
        }
    }

    // Other value-position paths with their own `Path` field. A path pattern is an `ExprPath` in
    // syn 2, so it is handled above.
    fn visit_expr_struct_mut(&mut self, es: &mut syn::ExprStruct) {
        syn::visit_mut::visit_expr_struct_mut(self, es);
        if es.qself.is_none() {
            self.lift_value_path(&mut es.path);
        }
    }

    fn visit_pat_struct_mut(&mut self, ps: &mut syn::PatStruct) {
        syn::visit_mut::visit_pat_struct_mut(self, ps);
        if ps.qself.is_none() {
            self.lift_value_path(&mut ps.path);
        }
    }

    fn visit_pat_tuple_struct_mut(&mut self, pt: &mut syn::PatTupleStruct) {
        syn::visit_mut::visit_pat_tuple_struct_mut(self, pt);
        if pt.qself.is_none() {
            self.lift_value_path(&mut pt.path);
        }
    }

    /// A relative path inside a macro cannot be lifted safely, since macro tokens may be data.
    /// Left alone it would silently name a different item, so it is rejected.
    fn visit_macro_mut(&mut self, mac: &mut Macro) {
        if let Some(span) = relative_path_root_in_tokens(&mac.tokens) {
            abort!(
                span,
                "decycle: a `super::`/`self::`-rooted path inside a macro invocation is not supported in a #[decycle] impl body";
                help = "decycle re-emits this impl inside a generated helper module, where the path would silently name a different item — and a macro's tokens cannot be rewritten safely. Use a `crate::`-rooted path instead, or bind the item to a name outside the macro first."
            )
        }
        syn::visit_mut::visit_macro_mut(self, mac);
    }

    /// A `use super::…;` or `use self::…;` inside a method body is rejected too. A `use` path must
    /// start with `crate`, `self`, `super`, `::` or a crate name, so it cannot name the alias
    /// module.
    fn visit_item_use_mut(&mut self, iu: &mut syn::ItemUse) {
        if let Some(span) = relative_use_root(&iu.tree) {
            abort!(
                span,
                "decycle: a `use super::…;` / `use self::…;` inside a #[decycle] impl body is not supported";
                help = "decycle re-emits this impl inside a generated helper module, where the import would silently resolve against a different module. Use a `crate::`-rooted import instead, or move it out to the module level."
            )
        }
        syn::visit_mut::visit_item_use_mut(self, iu);
    }
}

/// The span of a `super` or `self` token followed by `::`, anywhere in `tokens`. `Self` is not
/// matched: it means the same at any depth.
fn relative_path_root_in_tokens(tokens: &TokenStream) -> Option<proc_macro2::Span> {
    let toks: Vec<TokenTree> = tokens.clone().into_iter().collect();
    for (i, tt) in toks.iter().enumerate() {
        match tt {
            TokenTree::Ident(id) => {
                let name = id.to_string();
                if (name == "super" || name == "self")
                    && matches!(toks.get(i + 1), Some(TokenTree::Punct(p)) if p.as_char() == ':')
                {
                    return Some(id.span());
                }
            }
            TokenTree::Group(g) => {
                if let Some(span) = relative_path_root_in_tokens(&g.stream()) {
                    return Some(span);
                }
            }
            _ => {}
        }
    }
    None
}

/// The span of a `use` tree's leading `super`/`self` segment, if it has one.
fn relative_use_root(tree: &syn::UseTree) -> Option<proc_macro2::Span> {
    match tree {
        syn::UseTree::Path(p) => (p.ident == "super" || p.ident == "self").then(|| p.ident.span()),
        syn::UseTree::Group(g) => g.items.iter().find_map(relative_use_root),
        _ => None,
    }
}
