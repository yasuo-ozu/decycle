//! What a module gets when its engine's feature is off: an error that names the feature. Each
//! group is compiled only when its feature is off.

/// The `unroll_traits` feature is off.
#[cfg(not(feature = "unroll_traits"))]
mod unroll_traits_off {
    use subcrate::subcrate;

    #[subcrate(
        ::decycle,
        should_error = "the default engine `unroll_traits` is disabled: enable the `unroll_traits` feature of `decycle`, or write `#[decycle(wrap_types)]`",
        should_spanned = "#[decycle::decycle]",
        error_count = 1
    )]
    mod default_engine {
        #[decycle::decycle]
        mod m {
            #[decycle]
            pub trait Loop {
                fn step(&self, n: u32) -> u32;
            }
            pub struct A;
            impl Loop for A
            where
                A: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    n
                }
            }
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        should_error = "the default engine `unroll_traits` is disabled: enable the `unroll_traits` feature of `decycle`, or write `#[decycle(wrap_types)]`",
        should_spanned = "#[decycle::decycle(unroll_traits, recurse_level = 3)]",
        error_count = 1
    )]
    mod named_engine {
        #[decycle::decycle(unroll_traits, recurse_level = 3)]
        mod m {
            #[decycle]
            pub trait Loop {
                fn step(&self, n: u32) -> u32;
            }
            pub struct A;
            impl Loop for A
            where
                A: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    n
                }
            }
        }

        fn main() {}
    }

    // Its API and its runtime registry are gone too.
    #[subcrate(
        ::decycle,
        should_error = "unresolved import `decycle::unroll_traits`",
        should_error = "unresolved import `decycle::ranked`",
        should_error = "E0433",
        should_spanned = "__reentry",
        error_count = 3
    )]
    mod no_api {
        #[allow(unused_imports)]
        use decycle::ranked;
        #[allow(unused_imports)]
        use decycle::unroll_traits;

        fn main() {
            let _ = decycle::__reentry::scope();
        }
    }
}
