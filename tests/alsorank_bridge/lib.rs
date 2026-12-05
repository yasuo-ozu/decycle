//! Test-only bridge for the `also_rank` test.
//!
//! Builds `decycle_impl::finalize::FinalizeArgs` in code with a non-empty `also_rank`, as a
//! wrapper macro crate would, without the `#[decycle]` attribute. Everything is hardcoded (the
//! macro takes no input): the point is to test `also_rank` end to end (the projection-normalize
//! pre-pass and the `foreign_impls` injection), not to build a general bridge.

use decycle_impl::finalize::{finalize, AlsoRank, FinalizeArgs};
use proc_macro::TokenStream;
use syn::{parse_quote, ItemImpl, ItemTrait};
use template_quote::quote;

#[proc_macro]
pub fn also_rank_projection_demo(_input: TokenStream) -> TokenStream {
    let ca_trait: ItemTrait = parse_quote! {
        pub trait Ca {
            fn ca(&self, n: usize) -> usize;
        }
    };
    let cb_trait: ItemTrait = parse_quote! {
        pub trait Cb {
            fn cb(&self, n: usize) -> usize;
        }
    };

    // The cross-edge obligation is a projection, `<G as EmptyGroup>::Fill<B>` with
    // `Fill<B> = Group<B>`, like a wrapper macro's `<G as EmptyGroup>::Fill<Slot>`.
    // `also_rank.normalize` below rewrites it to `Group<B>` before ranking. Without that, no impl
    // matches the projection, the edge is not registered, and a call past the floor panics.
    let ca_impl: ItemImpl = parse_quote! {
        impl Ca for A
        where
            <G as EmptyGroup>::Fill<B>: Cb,
        {
            fn ca(&self, n: usize) -> usize {
                if n == 0 {
                    0
                } else {
                    Group(B).cb(n - 1) + 1
                }
            }
        }
    };
    let cb_impl: ItemImpl = parse_quote! {
        impl Cb for B
        where
            A: Ca,
        {
            fn cb(&self, n: usize) -> usize {
                if n == 0 {
                    0
                } else {
                    A.ca(n - 1) + 1
                }
            }
        }
    };

    // The concrete foreign impl that `also_rank.foreign_impls` adds to `replacing_table["Cb"]`.
    // It is never the rank-preserving `∀Slot` wrapper, which the caller must emit itself (see
    // `AlsoRank`). Its `B: Cb` bound is the cyclic bound decycle ranks, so `Group<B>: …Ranked`
    // reduces to `B: …Ranked`.
    let group_impl: ItemImpl = parse_quote! {
        impl Cb for Group<B>
        where
            B: Cb,
        {
            fn cb(&self, n: usize) -> usize {
                self.0.cb(n)
            }
        }
    };

    let also_rank = AlsoRank {
        normalize: vec![(
            parse_quote!(<G as EmptyGroup>::Fill<B>),
            parse_quote!(Group<B>),
        )],
        foreign_impls: vec![group_impl],
    };

    let args = FinalizeArgs {
        working_list: Vec::new(),
        traits: vec![ca_trait.clone(), cb_trait.clone()],
        contents: vec![ca_impl, cb_impl],
        recurse_level: 1,
        support_infinite_cycle: true,
        renames: Vec::new(),
        also_rank: vec![also_rank],
        decycle_path: Some(parse_quote!(::decycle)),
    };

    let generated = finalize(args);
    let out = quote! {
        pub struct A;
        pub struct B;
        pub struct G;
        pub struct Group<T>(pub T);
        pub trait EmptyGroup {
            type Fill<Slot>;
        }
        impl EmptyGroup for G {
            type Fill<Slot> = Group<Slot>;
        }
        #ca_trait
        #cb_trait
        #generated
    };
    out.into()
}
