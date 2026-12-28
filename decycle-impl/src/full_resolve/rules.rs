//! The rules of a trait: `decycle::rules((<pattern>) => { <predicates> }, ...)`.
//!
//! A rule says which predicates the impl of the trait for the types that match `<pattern>` has.
//! `(Vec<$t:ty>) => { $t: Tr }` stands for `impl<T: Tr> Tr for Vec<T>`. The rule is read where a
//! module uses the trait, and the module follows the bound through it, as it would through an impl
//! of its own.
//!
//! The pattern is a type in which a metavariable stands for a part: `$t:ty` (or just `$t`) for a
//! type, `$l:lifetime` for a lifetime and `$n:expr` for a const value (an array length, a const
//! argument). The generic parameters of the trait are variables too: the rule of a trait `Tr<S>`
//! is matched against the arguments of the bound (`X: Tr<u8>` gives `S = u8`), so its predicates
//! may name `S`. The pattern is compared with the type as the bound writes it, so `Vec<$t:ty>`
//! matches `Vec<A>`, not `::std::vec::Vec<A>`. coinduction reads the pattern as a `macro_rules!`
//! matcher. Its repetitions (`$(..)*`) are not supported here.
//!
//! A rule cannot name `Self`: it is read in the impls of other types. The predicates of a rule
//! that a module brings in with `#[decycle] use` are checked for relative names there
//! ([`check_relative_rules`](super::announced::check_relative_rules)).

use std::collections::HashSet;

use proc_macro2::{Delimiter, Group, Ident, Punct, Spacing, Span, TokenStream, TokenTree};
use proc_macro_error::abort;
use syn::ext::IdentExt;
use syn::parse::{Parse, ParseStream, Parser};
use syn::punctuated::Punctuated;
use syn::{
    AngleBracketedGenericArguments, GenericArgument, GenericParam, Generics, Lifetime, Path,
    PathArguments, Token, Type, WherePredicate,
};

use super::solve::{maybe_sized_types, sized_pred, split_predicates, TraitPred};
use crate::unify::Params;

/// Whether a `META` element of an announced trait holds its rules: `decycle::rules(..)`. The path
/// is never resolved, so it is compared by its last two segments.
pub(crate) fn is_rules_meta(path: &Path) -> bool {
    ends_with(path, "rules")
}

/// Whether `path` ends in `decycle::<last>`.
pub(crate) fn ends_with(path: &Path, last: &str) -> bool {
    let n = path.segments.len();
    n >= 2 && path.segments[n - 2].ident == "decycle" && path.segments[n - 1].ident == last
}

/// One rule of a trait, ready to match: the pattern and the predicates, with the metavariables
/// and the parameters of the trait as variables.
pub(crate) struct Rule {
    /// The variables: the metavariables of the pattern and the generic parameters of the trait.
    pub(crate) params: Params,
    /// The pattern, with each metavariable spelled as an ident of its own.
    pub(crate) pattern: Type,
    /// The arguments of the trait, as the rule matches them against the bound: the trait's own
    /// parameters (`<S>` for `Tr<S>`), or none.
    pub(crate) trait_args: PathArguments,
    /// The trait bounds of the predicates.
    pub(crate) preds: Vec<TraitPred>,
    /// The lifetime bounds of the predicates (`$t: 'static`). They take no part in the cycles.
    pub(crate) sides: Vec<WherePredicate>,
}

/// The kind of a metavariable.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Type,
    Lifetime,
    Const,
}

/// The raw rules: `(<pattern>) => { <predicates> }, ...`.
struct RawRules(Vec<(TokenStream, TokenStream)>);

impl Parse for RawRules {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let mut rules = Vec::new();
        while !input.is_empty() {
            let pattern;
            syn::parenthesized!(pattern in input);
            let pattern: TokenStream = pattern.parse()?;
            input.parse::<Token![=>]>()?;
            let preds;
            syn::braced!(preds in input);
            rules.push((pattern, preds.parse()?));
            if !input.is_empty() {
                input.parse::<Token![,]>()?;
            }
        }
        Ok(RawRules(rules))
    }
}

/// The rules in the arguments of `decycle::rules(..)`, for a trait with generics `generics`.
/// Aborts at the part that cannot be read.
pub(crate) fn parse_rules(args: TokenStream, generics: &Generics) -> Vec<Rule> {
    let RawRules(raw) = RawRules::parse
        .parse2(args)
        .unwrap_or_else(|e| abort!(e.span(), "decycle: invalid `decycle::rules`: {}", e));
    raw.into_iter()
        .map(|(pattern, preds)| rule(pattern, preds, generics))
        .collect()
}

fn rule(pattern: TokenStream, preds: TokenStream, generics: &Generics) -> Rule {
    let mut vars = Vec::new();
    let pattern_tokens = replace_metavariables(pattern.clone(), &mut vars, true);
    let preds_tokens = replace_metavariables(preds, &mut vars, false);
    reject_self(&pattern_tokens);
    reject_self(&preds_tokens);
    let pattern_ty: Type = syn::parse2(pattern_tokens).unwrap_or_else(|e| {
        abort!(
            pattern,
            "decycle: the pattern of a rule must be a type: {}", e;
            help = "write the type with metavariables, as `Vec<$t:ty>` or `($a:ty, $b:ty)`"
        )
    });
    let preds: Punctuated<WherePredicate, Token![,]> = Punctuated::parse_terminated
        .parse2(preds_tokens)
        .unwrap_or_else(|e| abort!(e.span(), "decycle: invalid predicates of a rule: {}", e));
    let mut params = Params {
        names: HashSet::new(),
        consts: HashSet::new(),
        lifetimes: HashSet::new(),
    };
    for (name, kind) in &vars {
        match kind {
            Kind::Type => {
                params.names.insert(placeholder(name).to_string());
            }
            Kind::Const => {
                params.names.insert(placeholder(name).to_string());
                params.consts.insert(placeholder(name).to_string());
            }
            Kind::Lifetime => {
                params.lifetimes.insert(lifetime(name).to_string());
            }
        }
    }
    let mut args = Punctuated::<GenericArgument, Token![,]>::new();
    for param in &generics.params {
        match param {
            GenericParam::Type(t) => {
                params.names.insert(t.ident.to_string());
                args.push(GenericArgument::Type(ident_type(&t.ident)));
            }
            GenericParam::Const(c) => {
                params.names.insert(c.ident.to_string());
                params.consts.insert(c.ident.to_string());
                args.push(GenericArgument::Type(ident_type(&c.ident)));
            }
            GenericParam::Lifetime(l) => {
                params.lifetimes.insert(l.lifetime.to_string());
                args.push(GenericArgument::Lifetime(l.lifetime.clone()));
            }
        }
    }
    let trait_args = if args.is_empty() {
        PathArguments::None
    } else {
        PathArguments::AngleBracketed(AngleBracketedGenericArguments {
            colon2_token: None,
            lt_token: Default::default(),
            args,
            gt_token: Default::default(),
        })
    };
    let maybe_sized = maybe_sized_types(preds.iter());
    let (mut preds, sides) = split_predicates(preds.iter());
    // As in an impl, a type is `Sized` unless the rule says `$t: ?Sized`.
    for (name, kind) in &vars {
        let name = placeholder(name);
        if *kind == Kind::Type && !maybe_sized.contains(&name.to_string()) {
            preds.push(sized_pred(ident_type(&name)));
        }
    }
    Rule {
        params,
        pattern: pattern_ty,
        trait_args,
        preds,
        sides,
    }
}

/// Abort at a `Self` in `tokens`. A rule is read in the impls of other types, where `Self` is
/// that impl's own type, not the type of the pattern.
fn reject_self(tokens: &TokenStream) {
    for tt in tokens.clone() {
        match tt {
            TokenTree::Ident(ident) if ident == "Self" => abort!(
                ident,
                "decycle: a rule cannot name `Self`";
                help = "name the type by the pattern and its metavariables, as `Wrapper<$t>: Marker` for the pattern `Wrapper<$t:ty>`"
            ),
            TokenTree::Group(group) => reject_self(&group.stream()),
            _ => {}
        }
    }
}

/// The type `ident`.
fn ident_type(ident: &Ident) -> Type {
    Type::Path(syn::TypePath {
        qself: None,
        path: crate::ident_to_path(ident),
    })
}

/// The ident a metavariable `$name` is spelled as (`$r#type` as `__decycle_rule_type`).
fn placeholder(name: &Ident) -> Ident {
    Ident::new(&format!("__decycle_rule_{}", name.unraw()), name.span())
}

/// The lifetime a metavariable `$name:lifetime` is spelled as.
fn lifetime(name: &Ident) -> Lifetime {
    Lifetime::new(&format!("'__decycle_rule_{}", name.unraw()), name.span())
}

/// The tokens of a lifetime metavariable.
fn lifetime_tokens(name: &Ident) -> [TokenTree; 2] {
    let mut quote = Punct::new('\'', Spacing::Joint);
    quote.set_span(name.span());
    [
        TokenTree::Punct(quote),
        TokenTree::Ident(Ident::new(
            &format!("__decycle_rule_{}", name.unraw()),
            name.span(),
        )),
    ]
}

/// `tokens` with each metavariable `$name` (in a pattern, also `$name:kind`) spelled as an ident
/// of its own. A pattern declares the metavariables in `vars`. Predicates use them.
fn replace_metavariables(
    tokens: TokenStream,
    vars: &mut Vec<(Ident, Kind)>,
    in_pattern: bool,
) -> TokenStream {
    let mut out = Vec::new();
    let mut iter = tokens.into_iter().peekable();
    while let Some(tt) = iter.next() {
        match tt {
            TokenTree::Punct(p) if p.as_char() == '$' => {
                let name = match iter.next() {
                    Some(TokenTree::Ident(name)) => name,
                    Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis => abort!(
                        g,
                        "decycle: repetitions are not supported in a rule";
                        help = "write one rule for each shape, as `($a:ty, $b:ty)` and `($a:ty, $b:ty, $c:ty)`"
                    ),
                    _ => abort!(p, "decycle: expected the name of a metavariable after `$`"),
                };
                let kind = if in_pattern {
                    let kind = fragment(&mut iter).unwrap_or(Kind::Type);
                    if vars.iter().any(|(n, _)| *n == name) {
                        abort!(name, "decycle: `${}` is bound twice in the pattern", name);
                    }
                    vars.push((name.clone(), kind));
                    kind
                } else {
                    match vars.iter().find(|(n, _)| *n == name) {
                        Some((_, kind)) => *kind,
                        None => abort!(
                            name,
                            "decycle: `${}` is not bound by the pattern of the rule",
                            name
                        ),
                    }
                };
                match kind {
                    Kind::Lifetime => out.extend(lifetime_tokens(&name)),
                    Kind::Type | Kind::Const => out.push(TokenTree::Ident(placeholder(&name))),
                }
            }
            TokenTree::Group(g) => {
                let mut group = Group::new(
                    g.delimiter(),
                    replace_metavariables(g.stream(), vars, in_pattern),
                );
                group.set_span(g.span());
                out.push(TokenTree::Group(group));
            }
            other => out.push(other),
        }
    }
    out.into_iter().collect()
}

/// The fragment specifier after a metavariable of a pattern (`:ty`), if there is one.
fn fragment(iter: &mut std::iter::Peekable<proc_macro2::token_stream::IntoIter>) -> Option<Kind> {
    match iter.peek() {
        Some(TokenTree::Punct(p)) if p.as_char() == ':' && p.spacing() == Spacing::Alone => {}
        _ => return None,
    }
    let colon = iter.next();
    let spec = match iter.next() {
        Some(TokenTree::Ident(spec)) => spec,
        _ => abort!(
            colon.map_or_else(Span::call_site, |c| c.span()),
            "decycle: expected a fragment specifier after `:`"
        ),
    };
    Some(match spec.to_string().as_str() {
        "ty" => Kind::Type,
        "lifetime" => Kind::Lifetime,
        "expr" => Kind::Const,
        other => abort!(
            spec,
            "decycle: `:{}` is not supported in the pattern of a rule", other;
            help = "use `$x:ty` for a type, `$x:lifetime` for a lifetime, or `$x:expr` for a const value"
        ),
    })
}
