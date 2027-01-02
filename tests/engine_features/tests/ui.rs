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

    // Under `module = path`, the module comes qualified, as the engine would emit it: an item with
    // `#[announce]` that uses bare names adds no error of its own.
    #[subcrate(
        ::decycle,
        should_error = "the default engine `unroll_traits` is disabled: enable the `unroll_traits` feature of `decycle`, or write `#[decycle(wrap_types)]`",
        should_spanned = "#[decycle::decycle(module = crate::m)]",
        error_count = 1
    )]
    mod module_path {
        #[decycle::decycle(module = crate::m)]
        mod m {
            #[decycle]
            pub trait Walk {
                fn walk(&self) -> u32;
            }
            #[decycle::announce::announce(announce = ::decycle::announce)]
            pub struct A(pub u32, pub ::core::option::Option<&'static B>);
            pub struct B(pub u32);
            impl Walk for A
            where
                B: Walk,
            {
                fn walk(&self) -> u32 {
                    self.0
                }
            }
            impl Walk for B
            where
                A: Walk,
            {
                fn walk(&self) -> u32 {
                    self.0
                }
            }
        }

        fn main() {
            use m::Walk as _;
            assert_eq!(m::A(1, None).walk(), 1);
        }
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

/// The `flatten_bounds` feature is off.
#[cfg(not(feature = "flatten_bounds"))]
mod flatten_bounds_off {
    use subcrate::subcrate;

    #[subcrate(
        ::decycle,
        should_error = "the `flatten_bounds` engine is disabled: enable the `flatten_bounds` feature of `decycle`, or write `#[decycle(wrap_types)]`",
        should_spanned = "#[decycle::decycle(flatten_bounds)]",
        error_count = 1
    )]
    mod named_engine {
        #[decycle::decycle(flatten_bounds)]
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

    // What only this engine reads, a rule, an announced type and `module = path`, adds no error of
    // its own, and the code that uses the module's items still builds.
    #[subcrate(
        ::decycle,
        should_error = "the `flatten_bounds` engine is disabled: enable the `flatten_bounds` feature of `decycle`, or write `#[decycle(wrap_types)]`",
        should_spanned = "#[decycle::decycle(flatten_bounds, module = crate::m)]",
        error_count = 1
    )]
    mod announced_items {
        #[decycle::announce::announce(
            announce = ::decycle::announce,
            allow_std_prelude = true,
            meta = decycle::rules((Vec<$t:ty>) => { $t: Count })
        )]
        pub trait Count {
            fn count(&self) -> usize;
        }

        impl<T: Count> Count for Vec<T> {
            fn count(&self) -> usize {
                self.iter().map(Count::count).sum()
            }
        }

        #[decycle::decycle(flatten_bounds, module = crate::m)]
        mod m {
            #[decycle]
            use crate::Count;

            #[decycle::announce::announce(announce = ::decycle::announce)]
            pub struct Node(pub ::std::vec::Vec<Node>);

            impl Count for Node
            where
                Vec<Node>: Count,
            {
                fn count(&self) -> usize {
                    1 + self.0.count()
                }
            }
        }

        fn main() {
            assert_eq!(m::Node(vec![]).count(), 1);
        }
    }

    // Its API, the announce-data part of `decycle::analysis`, and the end of its announce chain are
    // gone too.
    #[subcrate(
        ::decycle,
        should_error = "unresolved import `decycle::flatten_bounds`",
        should_error = "unresolved import `decycle::analysis::analyze_announced`",
        should_error = "E0433",
        should_spanned = "__flatten_bounds",
        error_count = 3
    )]
    mod no_api {
        #[allow(unused_imports)]
        use decycle::analysis::analyze_announced;
        #[allow(unused_imports)]
        use decycle::flatten_bounds;

        fn main() {
            decycle::__flatten_bounds!();
        }
    }
}
