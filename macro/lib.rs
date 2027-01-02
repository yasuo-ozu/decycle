//! The proc macros of the [`decycle`](https://docs.rs/decycle) crate. See its documentation.

use decycle_impl::proc_macro_error::*;
use proc_macro::{Span, TokenStream};
use syn::parse::{Parse, ParseStream};
use syn::*;
use template_quote::quote;

use decycle_impl::{check_trait, check_trait_structural};
#[cfg(feature = "unroll_traits")]
use decycle_impl::{process_module, process_module_at};
#[cfg(feature = "flatten_bounds")]
use decycle_impl::{process_module_flatten_bounds, process_module_flatten_bounds_at};
use decycle_impl::{process_module_structural, process_module_structural_at};

struct Args {
    decycle: Option<Path>,
    recurse_level: Option<usize>,
    support_infinite_cycle: Option<bool>,
    /// `unroll_traits`: the default engine, named.
    unroll_traits: bool,
    /// `wrap_types`, or `structural`, its old name.
    structural: bool,
    /// The span of the first `structural`, where the deprecation warning points.
    structural_alias: Option<proc_macro2::Span>,
    /// `flatten_bounds`: the flatten-bounds engine.
    flatten_bounds: bool,
    /// `module = path`, checked by `decycle_impl::module_path_error`.
    module: Option<Path>,
    /// The first repeated keyword: the span of its second occurrence, and its name. It is rejected
    /// only after the item is processed (see `reject_duplicate`).
    duplicate: Option<(proc_macro2::Span, &'static str)>,
}

impl Args {
    /// Records a repeated keyword. The first value is kept only so that parsing can finish.
    fn note_duplicate(&mut self, span: proc_macro2::Span, name: &'static str) {
        if self.duplicate.is_none() {
            self.duplicate = Some((span, name));
        }
    }
}

impl Parse for Args {
    fn parse(input: ParseStream) -> Result<Self> {
        let mut args = Args {
            decycle: None,
            recurse_level: None,
            support_infinite_cycle: None,
            unroll_traits: false,
            structural: false,
            structural_alias: None,
            flatten_bounds: false,
            module: None,
            duplicate: None,
        };
        syn::custom_keyword!(decycle);
        syn::custom_keyword!(marker);
        syn::custom_keyword!(mock);
        syn::custom_keyword!(alter_macro_name);
        syn::custom_keyword!(recurse_level);
        syn::custom_keyword!(support_infinite_cycle);
        syn::custom_keyword!(unroll_traits);
        syn::custom_keyword!(wrap_types);
        syn::custom_keyword!(structural);
        syn::custom_keyword!(flatten_bounds);
        syn::custom_keyword!(module);
        while !input.is_empty() {
            let lookahead = input.lookahead1();
            if lookahead.peek(unroll_traits) {
                let kw: unroll_traits = input.parse()?;
                if args.unroll_traits {
                    args.note_duplicate(kw.span, "unroll_traits");
                }
                args.unroll_traits = true;
            } else if lookahead.peek(wrap_types) {
                let kw: wrap_types = input.parse()?;
                if args.structural {
                    args.note_duplicate(kw.span, "wrap_types");
                }
                args.structural = true;
            } else if input.peek(structural) {
                // The old name of `wrap_types`. It still works, with a deprecation warning.
                let kw: structural = input.parse()?;
                if args.structural {
                    args.note_duplicate(kw.span, "structural");
                }
                args.structural = true;
                args.structural_alias.get_or_insert(kw.span);
            } else if lookahead.peek(flatten_bounds) {
                let kw: flatten_bounds = input.parse()?;
                if args.flatten_bounds {
                    args.note_duplicate(kw.span, "flatten_bounds");
                }
                args.flatten_bounds = true;
            } else if lookahead.peek(decycle) {
                let kw: decycle = input.parse()?;
                input.parse::<Token![=]>()?;
                let value = input.parse()?;
                if args.decycle.is_some() {
                    args.note_duplicate(kw.span, "decycle");
                } else {
                    args.decycle = Some(value);
                }
            } else if input.peek(marker) {
                let kw: marker = input.parse()?;
                abort!(
                    kw.span,
                    "`marker` was an option of `#[decycle]` on a trait, which was removed in 0.6";
                    help = "nothing replaces it: `#[announce]` requires every path in the trait to resolve outside the defining module, so spell them absolutely (`crate::..`, `::krate::..`)"
                )
            } else if input.peek(mock) {
                let kw: mock = input.parse()?;
                abort!(
                    kw.span,
                    "`mock` was an option of `#[decycle]` on a trait, which was removed in 0.6";
                    help = "announce the trait with `#[::decycle::announce::announce(announce = ::decycle::announce, mock = path::to::RealTrait)]`"
                )
            } else if input.peek(alter_macro_name) {
                let kw: alter_macro_name = input.parse()?;
                abort!(
                    kw.span,
                    "`alter_macro_name` was an option of `#[decycle]` on a trait, which was removed in 0.6";
                    help = "nothing replaces it: `#[decycle] use` the trait by its own name"
                )
            } else if lookahead.peek(module) {
                let kw: module = input.parse()?;
                input.parse::<Token![=]>()?;
                let value = input.parse()?;
                if args.module.is_some() {
                    args.note_duplicate(kw.span, "module");
                } else {
                    args.module = Some(value);
                }
            } else if lookahead.peek(recurse_level) {
                let kw: recurse_level = input.parse()?;
                input.parse::<Token![=]>()?;
                let lit: LitInt = input.parse()?;
                if args.recurse_level.is_some() {
                    args.note_duplicate(kw.span, "recurse_level");
                } else {
                    args.recurse_level = Some(lit.base10_parse()?);
                }
            } else if lookahead.peek(support_infinite_cycle) {
                let kw: support_infinite_cycle = input.parse()?;
                input.parse::<Token![=]>()?;
                let lit: LitBool = input.parse()?;
                if args.support_infinite_cycle.is_some() {
                    args.note_duplicate(kw.span, "support_infinite_cycle");
                } else {
                    args.support_infinite_cycle = Some(lit.value);
                }
            } else {
                abort!(
                    input.span(),
                    "keyword arguments should be one of 'decycle', 'module', 'recurse_level', 'support_infinite_cycle', 'unroll_traits', 'wrap_types', 'flatten_bounds'"
                )
            }
            if input.parse::<Token![,]>().is_err() {
                break;
            }
        }
        Ok(args)
    }
}

/// The `unroll_traits` engine, the default.
#[cfg(feature = "unroll_traits")]
fn unroll_traits(
    module: ItemMod,
    module_path: Option<&Path>,
    decycle_path: &Path,
    args: &Args,
) -> proc_macro2::TokenStream {
    // The engine rejects `recurse_level = 0` itself, for its programmatic callers too.
    let recurse_level = args.recurse_level.unwrap_or(10);
    let support_infinite_cycle = args.support_infinite_cycle.unwrap_or(true);
    match module_path {
        Some(module_path) => process_module_at(
            module,
            module_path,
            decycle_path,
            recurse_level,
            support_infinite_cycle,
        ),
        None => process_module(module, decycle_path, recurse_level, support_infinite_cycle),
    }
}

/// Without its feature, an engine is this error. Another engine behind a feature gets a stub like
/// it.
#[cfg(not(feature = "unroll_traits"))]
fn unroll_traits(
    module: ItemMod,
    module_path: Option<&Path>,
    decycle_path: &Path,
    _: &Args,
) -> proc_macro2::TokenStream {
    engine_disabled(
        module,
        module_path,
        decycle_path,
        "the default engine `unroll_traits`",
        "unroll_traits",
    )
}

/// The `flatten_bounds` engine.
#[cfg(feature = "flatten_bounds")]
fn flatten_bounds(
    module: ItemMod,
    module_path: Option<&Path>,
    decycle_path: &Path,
) -> proc_macro2::TokenStream {
    match module_path {
        Some(module_path) => process_module_flatten_bounds_at(module, module_path, decycle_path),
        None => process_module_flatten_bounds(module, decycle_path),
    }
}

/// Without its feature, the `flatten_bounds` engine is this error, as `unroll_traits` is.
#[cfg(not(feature = "flatten_bounds"))]
fn flatten_bounds(
    module: ItemMod,
    module_path: Option<&Path>,
    decycle_path: &Path,
) -> proc_macro2::TokenStream {
    engine_disabled(
        module,
        module_path,
        decycle_path,
        "the `flatten_bounds` engine",
        "flatten_bounds",
    )
}

/// The error for a module whose engine is behind a Cargo feature that is off. The module comes
/// with it as given (under `module = path`, qualified as an engine emits it), so that the code
/// that uses its items gets no errors of its own.
#[allow(dead_code)]
fn engine_disabled(
    module: ItemMod,
    module_path: Option<&Path>,
    decycle_path: &Path,
    engine: &str,
    feature: &str,
) -> ! {
    let module = decycle_impl::quiet_module(module, module_path, decycle_path);
    set_dummy(quote!(#module));
    abort!(
        Span::call_site(),
        "{} is disabled: enable the `{}` feature of `decycle`, or write `#[decycle(wrap_types)]`",
        engine,
        feature
    )
}

/// Rejects the first repeated keyword argument, at its second occurrence. Called only after
/// `set_dummy` holds the processed item, so the abort gives exactly one error.
fn reject_duplicate(args: &Args) {
    if let Some((span, name)) = &args.duplicate {
        abort!(span, "duplicate argument '{}'", name);
    }
}

/// The span of a `#[decycle]` attribute still on the item itself, when `#[decycle]` is written
/// twice. Attribute macros expand outermost first, so the outer one sees the inner one in `attrs`.
/// Caught here because the inner expansion would fail later with confusing errors.
///
/// Matched like a marker on an inner item (`decycle_impl::names_decycle_attribute`): bare
/// `#[decycle]`, or `#[<crate>::decycle]` where `<crate>` is `decycle` or the first segment of the
/// `decycle = …` argument.
fn pending_decycle_attr(attrs: &[Attribute], decycle_path: &Path) -> Option<proc_macro2::Span> {
    // A parsed path has a first segment; without one only `decycle` names the crate.
    let decycle = Ident::new("decycle", proc_macro2::Span::call_site());
    let decycle_crate = decycle_path
        .segments
        .first()
        .map_or(&decycle, |seg| &seg.ident);
    attrs
        .iter()
        .find(|attr| decycle_impl::names_decycle_attribute(attr, Some(decycle_crate)))
        .map(syn::spanned::Spanned::span)
}

/// Whether `attr` is a `#[decycle]` marker, bare or `<x>::decycle`. The args are not parsed yet
/// where this is used, so `<x>` may be any crate name.
fn names_decycle(attr: &Attribute) -> bool {
    decycle_impl::names_decycle_attribute(attr, None)
}

/// Removes the `#[decycle]` markers from the direct items of `module`, for the dummy set before the
/// arguments are parsed. Otherwise an abort while parsing them would leave the markers in the
/// dummy, each adding a "cannot find attribute `decycle`" error.
fn strip_inner_decycle_attrs(module: &mut ItemMod) {
    if let Some((_, items)) = module.content.as_mut() {
        for item in items {
            let attrs = match item {
                Item::Trait(ItemTrait { attrs, .. })
                | Item::TraitAlias(ItemTraitAlias { attrs, .. })
                | Item::Use(ItemUse { attrs, .. })
                | Item::Mod(ItemMod { attrs, .. }) => attrs,
                _ => continue,
            };
            attrs.retain(|attr| !names_decycle(attr));
        }
    }
}

#[proc_macro_error]
#[proc_macro_attribute]
pub fn decycle(attr: TokenStream, input: TokenStream) -> TokenStream {
    let module = parse::<ItemMod>(input.clone()).ok();
    set_dummy(match &module {
        Some(module) if !module.attrs.iter().any(names_decycle) => {
            let mut module = module.clone();
            strip_inner_decycle_attrs(&mut module);
            quote!(#module)
        }
        // Applied twice: the remaining outer `#[decycle]` expands the module with its markers.
        _ => input.clone().into(),
    });
    let args = parse_macro_input!(attr as Args);
    let decycle_path = args
        .decycle
        .clone()
        .unwrap_or_else(|| parse_quote!(::decycle));

    if let Some(module) = module {
        // Applied twice. The dummy is the raw input, whose remaining `#[decycle]` expands the
        // module, so this stays a single error.
        if let Some(span) = pending_decycle_attr(&module.attrs, &decycle_path) {
            abort!(span, "#[decycle] is already applied to this module")
        }
        // Every engine rejects `mod m;` and `mod m {}`: there is nothing to expand.
        if module
            .content
            .as_ref()
            // Not `is_none_or`: it needs Rust 1.82, and the MSRV is 1.71.
            .map_or(true, |(_, items)| items.is_empty())
        {
            abort!(
                Span::call_site(),
                "#[decycle] requires an inline module with at least one item"
            )
        }
        // An invalid `module = path` is reported after the module is expanded without it. Then the
        // dummy is a valid expansion and the error stays alone (the raw module would add an
        // `E0275` per cyclic bound).
        let module_path_error = args
            .module
            .as_ref()
            .and_then(|path| decycle_impl::module_path_error(path, &module.ident));
        let module_path = args.module.as_ref().filter(|_| module_path_error.is_none());
        if args.unroll_traits && args.structural {
            abort!(
                Span::call_site(),
                "`unroll_traits` and `wrap_types` are two engines: pick one"
            )
        }
        let ret = if args.flatten_bounds {
            // The flatten-bounds engine only rewrites `where` clauses: there is no other engine to
            // pick, and no rank.
            let other = if args.unroll_traits {
                Some("unroll_traits")
            } else if args.structural {
                Some("wrap_types")
            } else {
                None
            };
            if let Some(other) = other {
                abort!(
                    Span::call_site(),
                    "`flatten_bounds` and `{}` are two engines: pick one",
                    other
                )
            }
            if args.recurse_level.is_some() || args.support_infinite_cycle.is_some() {
                abort!(
                    Span::call_site(),
                    "recurse_level / support_infinite_cycle are not supported with `flatten_bounds`"
                )
            }
            flatten_bounds(module, module_path, &decycle_path)
        } else if args.structural {
            // The `wrap_types` engine has no ranks, so these options do not apply.
            if args.recurse_level.is_some() || args.support_infinite_cycle.is_some() {
                abort!(
                    Span::call_site(),
                    "recurse_level / support_infinite_cycle are not supported with `wrap_types`"
                )
            }
            match module_path {
                Some(module_path) => {
                    process_module_structural_at(module, module_path, &decycle_path)
                }
                None => process_module_structural(module, &decycle_path),
            }
        } else {
            unroll_traits(module, module_path, &decycle_path, &args)
        };
        // The old keyword warns inside the module, where `#[allow(deprecated)]` on it applies.
        let ret = match args.structural_alias {
            Some(span) => push_into_module(
                ret,
                deprecation_use(
                    span,
                    "`#[decycle(structural)]` is renamed `#[decycle(wrap_types)]`; the old name \
                     will be removed in a later release",
                ),
            ),
            None => ret,
        };
        // Process first, so the dummy is the valid expanded module. Then reject bad arguments:
        // their abort does not cascade.
        set_dummy(quote!(#ret));
        if let Some(err) = module_path_error {
            abort!(err.at, "{}", err.message; help = "{}", err.help)
        }
        reject_duplicate(&args);
        ret.into()
    } else if let Ok(item_trait) = parse::<ItemTrait>(input.clone()) {
        // The dummy is the raw trait here, so each abort below stays a single error.
        if let Some(span) = pending_decycle_attr(&item_trait.attrs, &decycle_path) {
            abort!(span, "#[decycle] is already applied to this trait")
        }
        // The engine options belong to the module; on a trait they would be dropped silently.
        let module_only = if args.unroll_traits {
            Some("unroll_traits")
        } else if args.structural {
            Some(if args.structural_alias.is_some() {
                "structural"
            } else {
                "wrap_types"
            })
        } else if args.flatten_bounds {
            Some("flatten_bounds")
        } else if args.recurse_level.is_some() {
            Some("recurse_level")
        } else if args.support_infinite_cycle.is_some() {
            Some("support_infinite_cycle")
        } else if args.module.is_some() {
            Some("module")
        } else {
            None
        };
        if let Some(name) = module_only {
            abort!(
                Span::call_site(),
                "`{}` applies to a `#[decycle]` module, not a trait", name;
                help = "write it on the enclosing `#[decycle] mod`"
            )
        }
        reject_duplicate(&args);
        // A trait outside a `#[decycle] mod` is announced, so that a `#[decycle] use` in any crate
        // can bring it into a module. `allow_std_prelude` keeps std prelude names (`Option`,
        // `Clone`, ..) working.
        let item = proc_macro2::TokenStream::from(input);
        quote! {
            #[#decycle_path::announce::announce(announce = #decycle_path::announce, allow_std_prelude = true)]
            #item
        }
        .into()
    } else if let Ok(mut item_use) = parse::<ItemUse>(input.clone()) {
        item_use.attrs.clear();
        abort!(
            Span::call_site(),
            "place it inside module annotated with #[decycle]";
            hint = r#"
            Example:
            #[decycle]
            mod some_module {{
                #[decycle]
                {}
            }}
         "#, quote!(#item_use).to_string()
        )
    } else {
        abort!(
            Span::call_site(),
            "not supported";
            hint = "#[decycle] supports an inline module"
        )
    }
}

#[cfg(feature = "unroll_traits")]
#[doc(hidden)]
#[proc_macro]
#[proc_macro_error]
pub fn __finalize(input: TokenStream) -> TokenStream {
    let args = parse_macro_input!(input as decycle_impl::finalize::FinalizeArgs);
    decycle_impl::finalize::finalize(args).into()
}

/// The end of the announce chain of a `#[decycle(flatten_bounds)]` module with `#[decycle] use`
/// items: it gets their definitions and the module's impls, and emits the impls solved.
#[cfg(feature = "flatten_bounds")]
#[doc(hidden)]
#[proc_macro]
#[proc_macro_error]
pub fn __flatten_bounds(input: TokenStream) -> TokenStream {
    decycle_impl::flatten_bounds_callback(input.into()).into()
}

/// `#[announce(.., decycle::check)]` calls this once, through `announce::check::checker`, with the
/// arguments (none, `unroll_traits` or `wrap_types`). It sees the trait as written: `#[cfg]` inside
/// it is not evaluated yet. It cannot be called by hand.
#[proc_macro_error]
#[proc_macro]
pub fn check(input: TokenStream) -> TokenStream {
    let input: proc_macro2::TokenStream = input.into();
    // With announce's query answered as the dummy, an `abort!` in the check still emits the item
    // and its trampoline next to the error.
    if let Ok(query) = parse2::<announce::format::Input>(input.clone()) {
        set_dummy(query.answer(&[]));
    }
    announce::check::checker(input, &[], |c| {
        let engine = parse_check_args(&c.args)?;
        match &c.item {
            Item::Trait(item_trait) => {
                match engine {
                    CheckEngine::UnrollTraits => check_trait(item_trait),
                    _ => check_trait_structural(item_trait),
                }
                Ok(match engine {
                    CheckEngine::Structural(span) => deprecation_use(
                        span,
                        "`decycle::check(structural)` is renamed `decycle::check(wrap_types)`; \
                         the old name will be removed in a later release",
                    ),
                    _ => proc_macro2::TokenStream::new(),
                })
            }
            other => Err(Error::new(
                // The item's first token: one token, so the position does not need span joining.
                template_quote::ToTokens::to_token_stream(other)
                    .into_iter()
                    .next()
                    .map_or_else(proc_macro2::Span::call_site, |t| t.span()),
                "`decycle::check` applies to a trait definition",
            )),
        }
    })
    .into()
}

/// Whose rules `decycle::check(..)` applies.
#[derive(Clone, Copy)]
enum CheckEngine {
    /// No argument, or `unroll_traits`.
    UnrollTraits,
    WrapTypes,
    /// `structural`, the old name of `wrap_types`, at this span.
    Structural(proc_macro2::Span),
}

/// Parses the arguments of `decycle::check(..)`: none or `unroll_traits` (the default engine's
/// rules), or `wrap_types` (`structural` is its old name).
fn parse_check_args(args: &proc_macro2::TokenStream) -> Result<CheckEngine> {
    if args.is_empty() {
        return Ok(CheckEngine::UnrollTraits);
    }
    syn::custom_keyword!(unroll_traits);
    syn::custom_keyword!(wrap_types);
    syn::custom_keyword!(structural);
    let parser = |input: ParseStream| {
        let engine = if input.peek(unroll_traits) {
            input.parse::<unroll_traits>()?;
            CheckEngine::UnrollTraits
        } else if input.peek(wrap_types) {
            input.parse::<wrap_types>()?;
            CheckEngine::WrapTypes
        } else {
            CheckEngine::Structural(input.parse::<structural>()?.span)
        };
        Ok(engine)
    };
    syn::parse::Parser::parse2(parser, args.clone()).map_err(|e| {
        Error::new(
            e.span(),
            "`decycle::check` takes no argument, `unroll_traits` or `wrap_types` (`decycle::check(wrap_types)`)",
        )
    })
}

/// A use of a `#[deprecated]` constant, spanned at `span`, so that rustc warns there with `note`.
/// A proc macro cannot emit a warning on stable Rust; this is the usual way round it. As an item,
/// it takes the lint level of the module it is put in.
fn deprecation_use(span: proc_macro2::Span, note: &str) -> proc_macro2::TokenStream {
    let name = Ident::new("structural", span);
    quote! {
        const _: () = {
            #[deprecated(note = #note)]
            #[allow(non_upper_case_globals)]
            const #name: () = ();
            #name
        };
    }
}

/// `module`, an expanded `mod m { .. }` with its attributes, with `item` added at the end of its
/// body. If no body is found, `item` goes after it.
fn push_into_module(
    module: proc_macro2::TokenStream,
    item: proc_macro2::TokenStream,
) -> proc_macro2::TokenStream {
    use proc_macro2::{Delimiter, Group, TokenTree};
    let mut tokens: Vec<TokenTree> = module.into_iter().collect();
    let body = (2..tokens.len()).find(|&i| {
        matches!(&tokens[i - 2], TokenTree::Ident(kw) if kw == "mod")
            && matches!(&tokens[i - 1], TokenTree::Ident(_))
            && matches!(&tokens[i], TokenTree::Group(g) if g.delimiter() == Delimiter::Brace)
    });
    match body.map(|i| (i, &tokens[i])) {
        Some((i, TokenTree::Group(group))) => {
            let mut stream = group.stream();
            stream.extend(item);
            let mut body = Group::new(Delimiter::Brace, stream);
            body.set_span(group.span());
            tokens[i] = TokenTree::Group(body);
            tokens.into_iter().collect()
        }
        _ => tokens.into_iter().chain(item).collect(),
    }
}
