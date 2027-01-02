//! The old names of the engines still work, with a deprecation warning, until a later release
//! removes them: `decycle::check(structural)` (now `decycle::check(wrap_types)`), and the API paths
//! `decycle::ranked` and `decycle::structural` (now `decycle::unroll_traits` and
//! `decycle::wrap_types`). The keyword `#[decycle(structural)]` is in `tests/ui.rs`
//! (`pass::structural_keyword_still_works`), and so are the warnings (`engine_names::`).

use syn::parse_quote;

fn module() -> syn::ItemMod {
    parse_quote! {
        mod m {
            #[decycle]
            pub trait Loop {
                fn step(&self, n: u32) -> u32;
            }
            pub struct A;
            impl Loop for A where A: Loop {
                fn step(&self, n: u32) -> u32 { n }
            }
        }
    }
}

#[test]
#[allow(deprecated)]
fn old_api_paths_name_the_same_items() {
    use decycle::{ranked, structural};
    let decycle: syn::Path = parse_quote!(::decycle);
    assert_eq!(
        structural::process_module(module(), &decycle).to_string(),
        decycle::wrap_types::process_module(module(), &decycle).to_string(),
    );
    // The ranked engine reports through `proc_macro_error`, so it can only run inside a proc macro;
    // naming its entry points is enough here.
    let _: fn(syn::ItemMod, &syn::Path, usize, bool) -> _ = ranked::process_module;
    let _: fn(syn::ItemMod, &syn::Path, usize, bool) -> _ = decycle::unroll_traits::process_module;
}

// `decycle::check(structural)` still checks the `wrap_types` engine's rules, which allow a default
// on a generic parameter.
#[allow(deprecated)]
mod old_check {
    #[decycle::announce::announce(announce = ::decycle::announce, decycle::check(structural))]
    pub trait Weigh<T = u8> {
        fn weigh(&self, t: T) -> usize;
    }

    impl Weigh for u8 {
        fn weigh(&self, t: u8) -> usize {
            (*self + t) as usize
        }
    }
}

#[test]
fn old_check_argument_still_works() {
    use old_check::Weigh as _;
    assert_eq!(3u8.weigh(4), 7);
}
