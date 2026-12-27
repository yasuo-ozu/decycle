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
