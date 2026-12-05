//! Test-only attribute macro that counts its own expansions.
//!
//! Neither engine may copy an attribute macro onto more than one copy of a method
//! (`decycle_impl::propagated_method_attrs`). An idempotent attribute still compiles when expanded
//! twice, so this macro reports how many times it ran.
//!
//! Each expansion takes the next ordinal for its label (`structural` and `ranked` count
//! separately) and puts it into a call at the start of the method body:
//!
//! ```ignore
//! crate::__decycle_attr_expansion_hit("structural", 1usize);
//! ```
//!
//! The test crate defines `__decycle_attr_expansion_hit` at its root and records the calls. Two
//! hits, or one hit with ordinal 2, means the attribute ran twice.

use proc_macro::TokenStream;
use quote::quote;
use std::collections::BTreeMap;
use std::sync::Mutex;
use syn::{parse_macro_input, ImplItemFn, LitStr};

/// label → expansions so far. Proc-macro state lives for one crate's compilation, which is the
/// scope we count in.
static COUNTS: Mutex<BTreeMap<String, usize>> = Mutex::new(BTreeMap::new());

/// Instrument a trait-impl method: `#[attrcount::count_expansions(<label>)]`.
#[proc_macro_attribute]
pub fn count_expansions(attr: TokenStream, item: TokenStream) -> TokenStream {
    let label = attr.to_string().trim().to_string();
    let ordinal = {
        let mut counts = COUNTS.lock().unwrap();
        let n = counts.entry(label.clone()).or_insert(0);
        *n += 1;
        *n
    };
    let mut f = parse_macro_input!(item as ImplItemFn);
    let label = LitStr::new(&label, proc_macro2::Span::call_site());
    let hit: syn::Stmt = syn::parse_quote! {
        crate::__decycle_attr_expansion_hit(#label, #ordinal);
    };
    f.block.stmts.insert(0, hit);
    quote!(#f).into()
}
