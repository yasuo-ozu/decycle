//! Test-only bridge for the engines' programmatic entry points.
//!
//! `ranked::process_module` cannot be called from a plain integration test: the ranked engine
//! reports through `proc_macro_error`, whose API panics outside a proc-macro entry point. So the
//! call is made here, inside a real `#[proc_macro_error]` function, exactly the way a wrapper macro
//! crate would make it.

use decycle_impl::analysis::{analyze_items, peel_generic_args, Graph, PathKey};
use decycle_impl::ranked::process_module;
use proc_macro::TokenStream;
use proc_macro_error::proc_macro_error;
use syn::punctuated::Punctuated;
use syn::{parse_macro_input, parse_quote, ItemMod, Path, Token};

/// Expands the module with the ranked engine several times in this one process, and asserts that
/// every expansion is the same token stream. The output is the first one.
///
/// Each `HashMap` hashes with its own keys, so emitting tokens while iterating one shows up here
/// as two runs that differ (and across builds, as an expansion that changes between builds).
#[proc_macro_attribute]
#[proc_macro_error]
pub fn expand_repeatedly(_attr: TokenStream, input: TokenStream) -> TokenStream {
    let module = parse_macro_input!(input as ItemMod);
    let decycle: syn::Path = parse_quote!(::decycle);

    let first = process_module(module.clone(), &decycle, 2, true);
    for run in 1..8 {
        let again = process_module(module.clone(), &decycle, 2, true);
        assert_eq!(
            first.to_string(),
            again.to_string(),
            "expansion {run} of the same module differs from the first"
        );
    }
    first.into()
}

/// The graph of `module`'s items for the traits listed in `attr` (`path, path, ..`).
fn graph_of(attr: TokenStream, module: &ItemMod) -> syn::Result<Graph> {
    let traits = syn::parse::Parser::parse(Punctuated::<Path, Token![,]>::parse_terminated, attr)?;
    let traits = traits.into_iter().map(PathKey::from).collect();
    let items = module.content.as_ref().map_or(&[][..], |(_, items)| items);
    Ok(analyze_items(items, &traits, peel_generic_args))
}

/// Expands the module with `ranked::process_module_with_graph` (`recurse_level` 2, unbounded),
/// over the graph `analyze_items` gives for the traits listed in the attribute.
#[proc_macro_attribute]
#[proc_macro_error]
pub fn ranked_with_graph(attr: TokenStream, input: TokenStream) -> TokenStream {
    let module = parse_macro_input!(input as ItemMod);
    let graph = match graph_of(attr, &module) {
        Ok(graph) => graph,
        Err(e) => return e.to_compile_error().into(),
    };
    decycle_impl::ranked::process_module_with_graph(
        module,
        &graph,
        &parse_quote!(::decycle),
        2,
        true,
    )
    .into()
}

/// Expands the module with `structural::process_module_with_graph`, over the graph
/// `analyze_items` gives for the traits listed in the attribute.
#[proc_macro_attribute]
#[proc_macro_error]
pub fn structural_with_graph(attr: TokenStream, input: TokenStream) -> TokenStream {
    let module = parse_macro_input!(input as ItemMod);
    let graph = match graph_of(attr, &module) {
        Ok(graph) => graph,
        Err(e) => return e.to_compile_error().into(),
    };
    decycle_impl::structural::process_module_with_graph(module, &graph, &parse_quote!(::decycle))
        .into()
}

/// `structural_with_graph`, on a module with no cycle (the engine passes the rewritten module
/// through), which also checks where each bound of the rewritten impls is located: the first token
/// of its bounded type and of each of its traits must be on a line of the impl it is written into.
/// If one is not, the expansion is a compile error that says which. A bound copied from another
/// impl's header used to keep that header's locations, so a diagnostic about it pointed there.
#[proc_macro_attribute]
#[proc_macro_error]
pub fn structural_with_graph_checking_locations(
    attr: TokenStream,
    input: TokenStream,
) -> TokenStream {
    use syn::spanned::Spanned;
    let module = parse_macro_input!(input as ItemMod);
    let graph = match graph_of(attr, &module) {
        Ok(graph) => graph,
        Err(e) => return e.to_compile_error().into(),
    };
    let out = decycle_impl::structural::process_module_with_graph(
        module.clone(),
        &graph,
        &parse_quote!(::decycle),
    );
    let rewritten: ItemMod = match syn::parse2(out.clone()) {
        Ok(m) => m,
        Err(e) => return e.to_compile_error().into(),
    };
    let impls = |m: &ItemMod| -> Vec<syn::ItemImpl> {
        let items = m.content.as_ref().map_or(&[][..], |(_, items)| items);
        items
            .iter()
            .filter_map(|item| match item {
                syn::Item::Impl(im) => Some(im.clone()),
                _ => None,
            })
            .collect()
    };
    for (given, written) in impls(&module).iter().zip(impls(&rewritten)) {
        let first = given.impl_token.span.unwrap().line();
        let last = given.brace_token.span.close().unwrap().line();
        let Some(where_clause) = &written.generics.where_clause else {
            continue;
        };
        for pred in &where_clause.predicates {
            let syn::WherePredicate::Type(pt) = pred else {
                continue;
            };
            let spans =
                std::iter::once(pt.bounded_ty.span()).chain(pt.bounds.iter().map(|b| b.span()));
            for span in spans {
                let line = span.unwrap().line();
                if line < first || line > last {
                    let message = format!(
                        "the bound `{}` of the impl on lines {first} to {last} is located on \
                         line {line}",
                        quote::ToTokens::to_token_stream(pred)
                    );
                    return syn::Error::new(given.impl_token.span, message)
                        .to_compile_error()
                        .into();
                }
            }
        }
    }
    out.into()
}
