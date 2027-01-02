//! UI tests: programs that must not compile, with the diagnostics each must give, and at the end
//! (`pass`) programs that must compile and run.
//!
//! Each case is a `#[subcrate(::decycle, ..)]` module. `subcrate` turns it into a `#[test]` of the
//! same name, which compiles the module body as a crate of its own (`rustc --emit=metadata`, linked
//! against this build of `decycle`) and checks what rustc reports:
//!
//! * `should_error = "text"`: it fails to compile, and some error (notes and help included)
//!   contains `text`. Each one must hold.
//! * `should_spanned = "code"`: some diagnostic underlines exactly `code` (whitespace ignored).
//! * `should_not_error = "text"`: no error contains `text`.
//! * `error_count = N`: exactly `N` errors. Without it, an extra error still passes.
//!
//! Check decycle's own messages (and their help) in full, and rustc's by their headline, which
//! stays the same across rustc releases. The cases hold on 1.96.0, 1.99.1, 1.100.0 and nightly
//! 1.101. Where rustc's output differs between versions, check only what they share. Nightly widens
//! some of decycle's spans, so name a span only where stable and nightly agree.
//!
//! The module body is the case's crate root, so `crate::` in it means the case. But the body is
//! also the input of `#[subcrate]` in `tests/ui.rs`, where rustc rejects or warns about some syntax
//! (a file module `mod m;`, a trait alias); such code must come from a `macro_rules!` in the case.
//! In a failing case's output, line 1 is the line of its `mod <name> {`.
//!
//! ```text
//! cargo test --test ui ranked_floor_by_elimination   # one case
//! cargo test --test ui opt_out::                     # one group
//! ```
//!
//! `subcrate` links each case against the newest `decycle` that the running toolchain built, so a
//! later build of `decycle` with other features in the same target directory (such as the `no_std`
//! CI steps) changes what the cases see; build those in another target directory. If a crate that
//! `decycle` depends on was built by another toolchain in the same target directory, the case fails
//! with `E0514` or `E0519` and says so; give each toolchain its own `CARGO_TARGET_DIR` then.

/// Arguments and markers: what `#[decycle]` accepts, where, and how often.
mod arguments {
    use subcrate::subcrate;

    #[subcrate(
        ::decycle,
        should_error = "`alter_macro_name` was an option of `#[decycle]` on a trait, which was removed in 0.6",
        should_error = "nothing replaces it: `#[decycle] use` the trait by its own name",
        should_spanned = "alter_macro_name"
    )]
    mod alter_macro_name_removed {
        #[decycle::decycle(alter_macro_name = Renamed)]
        pub trait T {
            fn f(&self);
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        should_error = "`marker` was an option of `#[decycle]` on a trait, which was removed in 0.6",
        should_error = "nothing replaces it: `#[announce]` requires every path in the trait to resolve outside the defining module, so spell them absolutely (`crate::..`, `::krate::..`)",
        should_spanned = "marker"
    )]
    mod trait_marker_removed {
        pub struct Marker;

        #[decycle::decycle(marker = Marker)]
        pub trait T {
            fn f(&self) -> Marker;
        }

        fn main() {}
    }

    // The value has a comma (`M<u8, u16>`). Skipping it only up to the first comma used to leave
    // `u16>` behind, which gave a generic "keyword arguments should be one of" error instead of
    // this one.
    #[subcrate(
        ::decycle,
        should_error = "`marker` was an option of `#[decycle]` on a trait, which was removed in 0.6",
        should_error = "nothing replaces it: `#[announce]` requires every path in the trait to resolve outside the defining module, so spell them absolutely (`crate::..`, `::krate::..`)",
        should_spanned = "marker"
    )]
    mod trait_marker_generic_removed {
        pub struct M<A, B>(pub A, pub B);

        #[decycle::decycle(marker = M<u8, u16>)]
        pub trait T {
            fn f(&self) -> M<u8, u16>;
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        should_error = "`mock` was an option of `#[decycle]` on a trait, which was removed in 0.6",
        should_error = "announce the trait with `#[::decycle::announce::announce(announce = ::decycle::announce, mock = path::to::RealTrait)]`",
        should_spanned = "mock"
    )]
    mod trait_mock_removed {
        pub mod real {
            pub trait Size {
                fn size(&self) -> usize;
            }
        }

        pub mod stand {
            #[decycle::decycle(mock = crate::real::Size)]
            pub trait Size {
                fn size(&self) -> usize;
            }
        }

        fn main() {}
    }

    // The value `crate::real::Size<u8, u16>` ends at the comma after its `>`, so the argument after
    // it does not add an error.
    #[subcrate(
        ::decycle,
        should_error = "`mock` was an option of `#[decycle]` on a trait, which was removed in 0.6",
        should_error = "announce the trait with `#[::decycle::announce::announce(announce = ::decycle::announce, mock = path::to::RealTrait)]`",
        should_spanned = "mock"
    )]
    mod trait_mock_generic_removed {
        #[decycle::decycle(mock = crate::real::Size<u8, u16>, recurse_level = 3)]
        mod m {
            #[decycle]
            pub trait T {
                fn f(&self) -> usize;
            }
            pub struct A;
            impl T for A {
                fn f(&self) -> usize {
                    0
                }
            }
        }

        fn main() {}
    }

    // On a trait, this option used to be dropped silently.
    #[subcrate(
        ::decycle,
        should_error = "`recurse_level` applies to a `#[decycle]` module, not a trait",
        should_error = "write it on the enclosing `#[decycle] mod`",
        should_spanned = "#[decycle::decycle(recurse_level = 3)]"
    )]
    mod trait_recurse_level_option {
        #[decycle::decycle(recurse_level = 3)]
        pub trait T {
            fn f(&self) -> usize;
        }

        fn main() {}
    }

    // On a trait, this option used to be dropped silently.
    #[subcrate(
        ::decycle,
        should_error = "`wrap_types` applies to a `#[decycle]` module, not a trait",
        should_error = "write it on the enclosing `#[decycle] mod`",
        should_spanned = "#[decycle::decycle(wrap_types)]"
    )]
    mod trait_structural_option {
        #[decycle::decycle(wrap_types)]
        pub trait T {
            fn f(&self) -> usize;
        }

        fn main() {}
    }

    // A repeated argument used to be accepted, and the last one won
    // (`recurse_level = 5, recurse_level = 2` gave 2). The error points at the second one.
    #[subcrate(
        ::decycle,
        should_error = "duplicate argument 'recurse_level'",
        should_spanned = "recurse_level"
    )]
    mod duplicate_arg {
        #[decycle::decycle(recurse_level = 5, recurse_level = 2)]
        mod m {
            #[decycle]
            pub trait Loop {
                fn step(&self, n: u32) -> u32;
            }

            pub struct A;
            pub struct B;

            impl Loop for A
            where
                B: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        B.step(n - 1) + 1
                    }
                }
            }

            impl Loop for B
            where
                A: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        A.step(n - 1) + 1
                    }
                }
            }
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        should_error = "recurse_level must be at least 1",
        should_error = "at level 0 the delegating impl would dispatch straight to the rank floor",
        should_error = "overflow evaluating the requirement `X: A`",
        should_spanned = "#[decycle::decycle(recurse_level = 0)]"
    )]
    mod recurse_level_zero {
        #[decycle::decycle(recurse_level = 0)]
        mod m {
            #[decycle]
            trait A {
                fn a(&self) -> usize;
            }
            struct X;
            impl A for X
            where
                X: A,
            {
                fn a(&self) -> usize {
                    0
                }
            }
        }

        fn main() {}
    }

    // These arguments used to be dropped without a word. The worst was `structural`: written on the
    // trait, it silently gave the ranked engine. The other arguments show that none of them is
    // read.
    #[subcrate(
        ::decycle,
        should_error = "#[decycle] takes no arguments on an item inside a #[decycle] module",
        should_error = "engine options (`unroll_traits`, `wrap_types`, `flatten_bounds`, `recurse_level`, `support_infinite_cycle`) belong on the enclosing `#[decycle] mod`",
        should_error = "overflow evaluating the requirement `A: Tr`",
        should_error = "overflow evaluating the requirement `B: Tr`"
    )]
    mod inner_decycle_attr_args {
        use decycle::decycle;

        #[decycle]
        mod m {
            #[decycle(wrap_types, recurse_level = 0, decycle = ::nope, bogus_keyword)]
            pub trait Tr {
                fn f(&self) -> u32;
            }

            pub struct A;
            pub struct B;

            impl Tr for A
            where
                B: Tr,
            {
                fn f(&self) -> u32 {
                    B.f() + 1
                }
            }

            impl Tr for B
            where
                A: Tr,
            {
                fn f(&self) -> u32 {
                    0
                }
            }
        }

        fn main() {}
    }

    // The same check on a `#[decycle] use` in a structural module. `decycle = path` used to be
    // dropped there silently.
    #[subcrate(
        ::decycle,
        should_error = "#[decycle] takes no arguments on an item inside a #[decycle] module",
        should_error = "engine options (`unroll_traits`, `wrap_types`, `flatten_bounds`, `recurse_level`, `support_infinite_cycle`) belong on the enclosing `#[decycle] mod`",
        should_error = "overflow evaluating the requirement `A: Ev`",
        should_error = "overflow evaluating the requirement `B: Ev`"
    )]
    mod inner_decycle_use_args_structural {
        use decycle::decycle;

        mod ext {
            pub trait Ev {
                fn ev(&self) -> i64;
            }
        }

        #[decycle(wrap_types)]
        mod m {
            #[decycle(decycle = ::nope)]
            use crate::ext::Ev;

            pub struct A;
            pub struct B;

            impl Ev for A
            where
                B: Ev,
            {
                fn ev(&self) -> i64 {
                    B.ev() + 1
                }
            }

            impl Ev for B
            where
                A: Ev,
            {
                fn ev(&self) -> i64 {
                    0
                }
            }
        }

        fn main() {}
    }

    // The ranked engine used to check only the first `#[decycle]` of an item; here the second one
    // has the arguments.
    #[subcrate(
        ::decycle,
        should_error = "#[decycle] takes no arguments on an item inside a #[decycle] module",
        should_error = "engine options (`unroll_traits`, `wrap_types`, `flatten_bounds`, `recurse_level`, `support_infinite_cycle`) belong on the enclosing `#[decycle] mod`"
    )]
    mod duplicate_marker_args {
        use decycle::decycle;

        #[decycle]
        mod m {
            #[decycle]
            #[decycle(recurse_level = 3)]
            pub trait Tr {
                fn f(&self) -> u32;
            }

            pub struct A;

            impl Tr for A {
                fn f(&self) -> u32 {
                    0
                }
            }
        }

        fn main() {}
    }

    // The structural engine always checked every marker.
    #[subcrate(
        ::decycle,
        should_error = "#[decycle] takes no arguments on an item inside a #[decycle] module",
        should_error = "engine options (`unroll_traits`, `wrap_types`, `flatten_bounds`, `recurse_level`, `support_infinite_cycle`) belong on the enclosing `#[decycle] mod`"
    )]
    mod duplicate_marker_args_structural {
        use decycle::decycle;

        #[decycle(wrap_types)]
        mod m {
            #[decycle]
            #[decycle(recurse_level = 3)]
            pub trait Tr {
                fn f(&self) -> u32;
            }

            pub struct A;

            impl Tr for A {
                fn f(&self) -> u32 {
                    0
                }
            }
        }

        fn main() {}
    }

    // This used to give a confusing error: "paths with multiple super segments are not supported",
    // with no `super` in the code.
    #[subcrate(
        ::decycle,
        should_error = "#[decycle] is already applied to this module"
    )]
    mod double_decycle_module {
        #[decycle::decycle]
        #[decycle::decycle]
        mod m {
            #[decycle]
            pub trait Loop {
                fn step(&self, n: u32) -> u32;
            }

            pub struct A;
            pub struct B;

            impl Loop for A
            where
                B: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        B.step(n - 1) + 1
                    }
                }
            }

            impl Loop for B
            where
                A: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        A.step(n - 1) + 1
                    }
                }
            }
        }

        fn main() {}
    }

    // This used to announce the trait twice, and fail later on the second definition of its
    // trampoline macro.
    #[subcrate(
        ::decycle,
        should_error = "#[decycle] is already applied to this trait"
    )]
    mod double_decycle_trait {
        #[decycle::decycle]
        #[decycle::decycle]
        pub trait T {
            fn f(&self) -> usize;
        }

        fn main() {}
    }
}

/// The `module = path` argument.
mod module_argument {
    use subcrate::subcrate;

    // The error points at the second `module`.
    #[subcrate(
        ::decycle,
        should_error = "duplicate argument 'module'",
        should_spanned = "module"
    )]
    mod module_duplicate {
        #[decycle::decycle(wrap_types, module = crate::m, module = crate::m)]
        mod m {
            #[decycle]
            pub trait Loop {
                fn step(&self, n: u32) -> u32;
            }

            pub struct A;
            pub struct B;

            impl Loop for A
            where
                B: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        B.step(n - 1) + 1
                    }
                }
            }

            impl Loop for B
            where
                A: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        A.step(n - 1) + 1
                    }
                }
            }
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        should_error = "`module` is the path of a module, which takes no generic arguments",
        should_error = "write the module path alone: `module = crate::..::m`",
        should_spanned = "<u8>"
    )]
    mod module_generic_args {
        #[decycle::decycle(module = crate::m<u8>)]
        mod m {
            #[decycle]
            pub trait Loop {
                fn step(&self, n: u32) -> u32;
            }

            pub struct A;
            pub struct B;

            impl Loop for A
            where
                B: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        B.step(n - 1) + 1
                    }
                }
            }

            impl Loop for B
            where
                A: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        A.step(n - 1) + 1
                    }
                }
            }
        }

        fn main() {}
    }

    // The engines re-spell the module's types with this path, so a path to another module would
    // silently mean other types.
    #[subcrate(
        ::decycle,
        should_error = "`module` must name the module it is on: it ends in `other`, but the module is `m`",
        should_error = "write this module's own path, ending in `m`",
        should_spanned = "other"
    )]
    mod module_last_segment_mismatch {
        #[decycle::decycle(module = crate::other)]
        mod m {
            #[decycle]
            pub trait Loop {
                fn step(&self, n: u32) -> u32;
            }

            pub struct A;
            pub struct B;

            impl Loop for A
            where
                B: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        B.step(n - 1) + 1
                    }
                }
            }

            impl Loop for B
            where
                A: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        A.step(n - 1) + 1
                    }
                }
            }
        }

        fn main() {}
    }

    // One error for each module (ranked and structural), at the argument: each name qualified with
    // the path (`crate::nowhere::r::X`) fails on the same `nowhere` token and adds no error of its
    // own.
    #[subcrate(
        ::decycle,
        should_error = "cannot find `nowhere` in",
        should_spanned = "nowhere",
        error_count = 2
    )]
    mod module_missing_path {
        #[decycle::decycle(module = crate::nowhere::r)]
        pub mod r {
            #[decycle]
            pub trait Loop {
                fn step(&self) -> u32;
            }

            pub struct Leaf;
            pub struct Holder(pub Leaf);
            pub struct A;
            pub struct B;

            impl Loop for A
            where
                B: Loop,
            {
                fn step(&self) -> u32 {
                    1
                }
            }

            impl Loop for B
            where
                A: Loop,
            {
                fn step(&self) -> u32 {
                    2
                }
            }
        }

        #[decycle::decycle(wrap_types, module = crate::nowhere::s)]
        pub mod s {
            #[decycle]
            pub trait Loop {
                fn step(&self) -> u32;
            }

            pub struct Leaf;
            pub struct Holder(pub Leaf);
            pub struct A;
            pub struct B;

            impl Loop for A
            where
                B: Loop,
            {
                fn step(&self) -> u32 {
                    1
                }
            }

            impl Loop for B
            where
                A: Loop,
            {
                fn step(&self) -> u32 {
                    2
                }
            }
        }

        fn main() {}
    }

    // A relative path (`m`, `self::m`, `super::m`) means something else at each place it is
    // written. The module is still expanded, without the path, so this error is the only one.
    #[subcrate(
        ::decycle,
        should_error = "`module` must be the absolute path of this module",
        should_error = "start it at the crate root: `module = crate::..::m`",
        should_spanned = "self::m",
        error_count = 1
    )]
    mod module_not_absolute {
        #[decycle::decycle(module = self::m)]
        mod m {
            #[decycle]
            pub trait Loop {
                fn step(&self, n: u32) -> u32;
            }

            pub struct A;
            pub struct B;

            impl Loop for A
            where
                B: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        B.step(n - 1) + 1
                    }
                }
            }

            impl Loop for B
            where
                A: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        A.step(n - 1) + 1
                    }
                }
            }
        }

        fn main() {}
    }

    // On a trait, `module` would be dropped silently.
    #[subcrate(
        ::decycle,
        should_error = "`module` applies to a `#[decycle]` module, not a trait",
        should_error = "write it on the enclosing `#[decycle] mod`",
        should_spanned = "#[decycle::decycle(module = crate::T)]"
    )]
    mod module_on_trait {
        #[decycle::decycle(module = crate::T)]
        pub trait T {
            fn f(&self) -> usize;
        }

        fn main() {}
    }

    // `crate::a::r` is another module that also has a `Leaf`, so without the check the field
    // `crate::a::r::Leaf` would quietly be that module's. One error for each module (ranked and
    // structural).
    #[subcrate(
        ::decycle,
        should_error = "cannot find type `__DecycleModule_",
        should_error = "in module `crate::a::r`",
        should_error = "in module `crate::a::s`",
        error_count = 2
    )]
    mod module_wrong_path {
        pub mod a {
            pub mod r {
                pub struct Leaf;
            }
            pub mod s {
                pub struct Leaf;
            }
        }

        #[decycle::decycle(module = crate::a::r)]
        pub mod r {
            #[decycle]
            pub trait Loop {
                fn step(&self) -> u32;
            }

            pub struct Leaf;
            pub struct Holder(pub Leaf);
            pub struct A;
            pub struct B;

            impl Loop for A
            where
                B: Loop,
            {
                fn step(&self) -> u32 {
                    1
                }
            }

            impl Loop for B
            where
                A: Loop,
            {
                fn step(&self) -> u32 {
                    2
                }
            }
        }

        #[decycle::decycle(wrap_types, module = crate::a::s)]
        pub mod s {
            #[decycle]
            pub trait Loop {
                fn step(&self) -> u32;
            }

            pub struct Leaf;
            pub struct Holder(pub Leaf);
            pub struct A;
            pub struct B;

            impl Loop for A
            where
                B: Loop,
            {
                fn step(&self) -> u32 {
                    1
                }
            }

            impl Loop for B
            where
                A: Loop,
            {
                fn step(&self) -> u32 {
                    2
                }
            }
        }

        fn main() {}
    }
}

/// `decycle::check` on an announced trait.
mod check {
    use subcrate::subcrate;

    #[subcrate(
        ::decycle,
        should_error = "`decycle::check` takes no argument, `unroll_traits` or `wrap_types` (`decycle::check(wrap_types)`)",
        should_spanned = "ranked"
    )]
    mod check_bad_argument {
        #[decycle::announce::announce(announce = ::decycle::announce, decycle::check(ranked))]
        pub trait Tr {
            fn tr(&self) -> usize;
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        should_error = "`decycle::check` applies to a trait definition"
    )]
    mod check_not_a_trait {
        #[decycle::announce::announce(announce = ::decycle::announce, decycle::check)]
        pub struct S {
            pub a: u8,
        }

        fn main() {}
    }

    // Without the check the trait is announced fine, and the error only shows up later, where a
    // `#[decycle]` module uses it.
    #[subcrate(
        ::decycle,
        should_error = "decycle: `async fn` in method `go` of #[decycle] trait `Fut` is not supported — its `impl Future` return is an opaque type, like a return-position `impl Trait`",
        should_error = "return a boxed future (`-> Pin<Box<dyn Future<Output = ..>>>`), or declare an associated type on the trait and return it",
        should_spanned = "async"
    )]
    mod check_async_fn {
        #[decycle::announce::announce(announce = ::decycle::announce, decycle::check)]
        pub trait Fut {
            async fn go(&self) -> usize;
        }

        fn main() {}
    }

    // `check(wrap_types)` skips only the `unroll_traits` engine's rules (such as a default on a
    // generic parameter), not the rules both engines share.
    #[subcrate(
        ::decycle,
        should_error = "decycle: `async fn` in method `go` of #[decycle] trait `Fut` is not supported — its `impl Future` return is an opaque type, like a return-position `impl Trait`",
        should_error = "return a boxed future (`-> Pin<Box<dyn Future<Output = ..>>>`), or declare an associated type on the trait and return it",
        should_spanned = "async"
    )]
    mod check_structural_async_fn {
        #[decycle::announce::announce(announce = ::decycle::announce, decycle::check(wrap_types))]
        pub trait Fut<T = u8> {
            async fn go(&self, t: T) -> usize;
        }

        fn main() {}
    }

    // The same error that a `#[decycle]` module gives when it receives the trait.
    #[subcrate(
        ::decycle,
        should_error = "decycle: generic parameter `T` of #[decycle] trait `Ca` cannot have a default",
        should_error = "decycle re-spells every use of `Ca` with a synthesized rank argument inserted into the argument list the user WROTE, so each use site has to spell every parameter; a default lets a use site leave `T` out, and that expands to a rank-lowered path with too few arguments. Drop the `= u8` and write `T` at every use site.",
        should_spanned = "T = u8"
    )]
    mod check_default_param {
        #[decycle::announce::announce(announce = ::decycle::announce, decycle::check)]
        pub trait Ca<T = u8> {
            fn ca(&self, t: T) -> usize;
        }

        fn main() {}
    }

    // The trait path is absolute because announce checks the trait's paths first, and would report
    // a bare one instead.
    #[subcrate(
        ::decycle,
        should_error = "decycle: return-position `impl Trait` in method `ca` of #[decycle] trait `Ca` is not supported",
        should_error = "declare an associated type on the trait and return it instead (e.g. `type Output; fn m(&self) -> Self::Output`)",
        should_spanned = "-> impl ::core::iter::Iterator<Item = u8>"
    )]
    mod check_impl_trait_return {
        #[decycle::announce::announce(announce = ::decycle::announce, decycle::check)]
        pub trait Ca {
            fn ca(&self, n: usize) -> impl ::core::iter::Iterator<Item = u8>;
        }

        fn main() {}
    }

    // A trait that fails the check is still announced, so the `#[decycle] use` reports its own
    // error too. An `abort!` in the check used to drop announce's query, and the use had nothing to
    // expand.
    #[subcrate(
        ::decycle,
        should_error = "decycle: return-position `impl Trait` in method `ca` of #[decycle] trait `Ca` is not supported",
        should_error = "declare an associated type on the trait and return it instead (e.g. `type Output; fn m(&self) -> Self::Output`)",
        should_error = "decycle: cannot build unbounded re-entry (`support_infinite_cycle = true`) for method `ca`: it returns `impl Trait`, whose erased fn-pointer type is not nameable. Return a concrete or boxed type (e.g. `Box<dyn Trait>`), or set `support_infinite_cycle = false` for this cycle.",
        should_spanned = "-> impl ::core::iter::Iterator<Item = u8>"
    )]
    mod check_impl_trait_return_used {
        #[decycle::announce::announce(announce = ::decycle::announce, decycle::check)]
        pub trait Ca {
            fn ca(&self) -> impl ::core::iter::Iterator<Item = u8>;
        }

        #[decycle::decycle]
        mod m {
            #[decycle]
            use crate::Ca;

            pub struct A;

            impl Ca for A {
                fn ca(&self) -> ::core::iter::Once<u8> {
                    ::core::iter::once(0)
                }
            }
        }

        fn main() {}
    }
}

/// What a `#[decycle]` module may contain.
mod module_contents {
    use subcrate::subcrate;

    #[subcrate(
        ::decycle,
        should_error = "file not found for module `m`",
        should_error = "#[decycle] requires an inline module with at least one item",
        should_spanned = "#[decycle]",
        should_spanned = "mod m;"
    )]
    mod ranked_bodyless_module {
        use decycle::decycle;

        // `mod m;` comes from a macro, so that `tests/ui.rs` never has a file module in the input
        // of `#[subcrate]`: rustc 1.96 rejects that there (E0658).
        macro_rules! bodyless_module {
            () => {
                #[decycle]
                mod m;
            };
        }
        bodyless_module!();

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        should_error = "file not found for module `m`",
        should_error = "#[decycle] requires an inline module with at least one item",
        should_spanned = "#[decycle(wrap_types)]",
        should_spanned = "mod m;"
    )]
    mod structural_bodyless_module {
        use decycle::decycle;

        // `mod m;` comes from a macro, so that `tests/ui.rs` never has a file module in the input
        // of `#[subcrate]`: rustc 1.96 rejects that there (E0658).
        macro_rules! bodyless_module {
            () => {
                #[decycle(wrap_types)]
                mod m;
            };
        }
        bodyless_module!();

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        should_error = "#[decycle] is not supported in nested modules"
    )]
    mod nested_module {
        #[decycle::decycle]
        mod outer {
            #[decycle::decycle]
            mod inner {
                #[decycle]
                trait InnerTrait {
                    fn value(&self) -> i32;
                }

                struct Data(i32);

                impl InnerTrait for Data {
                    fn value(&self) -> i32 {
                        self.0
                    }
                }
            }
        }

        fn main() {}
    }

    // It used to be expanded on its own.
    #[subcrate(
        ::decycle,
        should_error = "#[decycle] is not supported in nested modules",
        should_spanned = "#[decycle::decycle]"
    )]
    mod structural_nested_module {
        #[decycle::decycle(wrap_types)]
        mod outer {
            #[decycle::decycle]
            mod inner {
                #[decycle]
                trait InnerTrait {
                    fn value(&self) -> i32;
                }

                struct Data(i32);

                impl InnerTrait for Data {
                    fn value(&self) -> i32 {
                        self.0
                    }
                }
            }
        }

        fn main() {}
    }

    // Neither engine reads the items of a nested module. The trait used to be expanded on its own,
    // as if it were outside any `#[decycle]` module.
    #[subcrate(
        ::decycle,
        should_error = "#[decycle] is not supported in nested modules",
        should_spanned = "#[decycle]"
    )]
    mod structural_nested_marker {
        use decycle::decycle;

        #[decycle(wrap_types)]
        mod outer {
            pub mod inner {
                use decycle::decycle;

                #[decycle]
                pub trait Ev {
                    fn ev(&self) -> i64;
                }
            }

            pub struct A;
            impl inner::Ev for A {
                fn ev(&self) -> i64 {
                    0
                }
            }
        }

        fn main() {}
    }

    // decycle cannot see what a macro expands to. A `macro_rules!` definition is fine
    // (`tests/macro_rules_in_module.rs`).
    #[subcrate(
        ::decycle,
        should_error = "macro is not supported in #[decycle] module",
        should_error = "cannot find macro `stray_macro` in this scope",
        should_spanned = "stray_macro!();"
    )]
    mod ranked_module_macro {
        use decycle::decycle;

        #[decycle]
        mod m {
            #[decycle]
            pub trait Ev {
                fn ev(&self) -> i64;
            }
            pub struct A;
            impl Ev for A {
                fn ev(&self) -> i64 {
                    0
                }
            }

            stray_macro!();
        }

        fn main() {}
    }

    // Nothing marks a cycle participant, so fail instead of silently expanding to nothing. The
    // structural engine accepts this (`pass::structural_acyclic_is_silent`).
    #[subcrate(
        ::decycle,
        should_error = "cannot detect traits nor `use` statement annotated with #[decycle]",
        should_spanned = "#[decycle]"
    )]
    mod ranked_no_decycle_trait {
        use decycle::decycle;

        #[decycle]
        mod m {
            pub trait Ev {
                fn ev(&self) -> i64;
            }
            pub struct A;
            impl Ev for A {
                fn ev(&self) -> i64 {
                    0
                }
            }
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        should_error = "place it inside module annotated with #[decycle]",
        should_spanned = "#[decycle::decycle]"
    )]
    mod use_outside {
        #[decycle::decycle]
        use core::fmt::Debug;

        fn main() {}
    }

    // L-m2: this used to panic inside the macro (`unimplemented!()`).
    #[subcrate(
        ::decycle,
        should_error = "unsupported item in an impl of a #[decycle] trait",
        should_error = "cannot find macro `some_unsupported_macro` in this scope",
        should_error = "overflow evaluating the requirement `A: m::Loop`",
        should_error = "overflow evaluating the requirement `B: m::Loop`",
        should_spanned = "some_unsupported_macro!();"
    )]
    mod unsupported_impl_item {
        #[decycle::decycle]
        mod m {
            #[decycle]
            pub trait Loop {
                fn step(&self, n: u32) -> u32;
            }

            pub struct A;
            pub struct B;

            impl Loop for A
            where
                B: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        B.step(n - 1) + 1
                    }
                }
            }

            impl Loop for B
            where
                A: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        A.step(n - 1) + 1
                    }
                }
                some_unsupported_macro!();
            }
        }

        fn main() {}
    }

    // An alias has nothing to carry through the cycle. It used to add an empty entry to the work
    // list, silently.
    #[subcrate(
        ::decycle,
        should_error = "#[decycle] is not supported on a trait alias",
        should_error = "trait aliases are experimental",
        should_spanned = "CaAlias"
    )]
    mod trait_alias {
        // The module comes from a macro, so that `tests/ui.rs` never has a trait alias in the input
        // of `#[subcrate]`: rustc warns there that this unstable syntax will become a hard error
        // (rust-lang/rust#154045).
        macro_rules! module_with_alias {
            () => {
                #[decycle::decycle]
                mod m {
                    #[decycle]
                    pub trait Ca {
                        fn ca(&self, n: usize) -> usize;
                    }

                    #[decycle]
                    trait CaAlias = Ca;

                    pub struct A;

                    impl Ca for A {
                        fn ca(&self, n: usize) -> usize {
                            n
                        }
                    }
                }
            };
        }
        module_with_alias!();

        fn main() {}
    }

    // The marker used to be left on the alias.
    #[subcrate(
        ::decycle,
        should_error = "#[decycle] is not supported on a trait alias",
        should_error = "trait aliases are experimental",
        should_spanned = "CaAlias"
    )]
    mod structural_trait_alias {
        // The module comes from a macro, so that `tests/ui.rs` never has a trait alias in the input
        // of `#[subcrate]`: rustc warns there that this unstable syntax will become a hard error
        // (rust-lang/rust#154045).
        macro_rules! module_with_alias {
            () => {
                #[decycle::decycle(wrap_types)]
                mod m {
                    #[decycle]
                    pub trait Ca {
                        fn ca(&self, n: usize) -> usize;
                    }

                    #[decycle]
                    trait CaAlias = Ca;

                    pub struct A;

                    impl Ca for A {
                        fn ca(&self, n: usize) -> usize {
                            n
                        }
                    }
                }
            };
        }
        module_with_alias!();

        fn main() {}
    }

    // L-M6: decycle re-emits the module's items two modules deeper, where such a path breaks.
    #[subcrate(
        ::decycle,
        should_error = "paths with multiple super segments are not supported inside #[decycle] modules; use crate::-rooted paths",
        should_error = "cannot find function `helper` in module `super::super`",
        should_error = "overflow evaluating the requirement `A: m::Loop`",
        should_error = "overflow evaluating the requirement `B: m::Loop`",
        should_spanned = "super::super::helper"
    )]
    mod super_super_path {
        mod outer {
            pub mod inner {
                #[decycle::decycle]
                pub mod m {
                    #[decycle]
                    pub trait Loop {
                        fn step(&self, n: u32) -> u32;
                    }
                    pub struct A;
                    pub struct B;
                    impl Loop for A
                    where
                        B: Loop,
                    {
                        fn step(&self, n: u32) -> u32 {
                            if n == 0 {
                                0
                            } else {
                                super::super::helper() + B.step(n - 1)
                            }
                        }
                    }
                    impl Loop for B
                    where
                        A: Loop,
                    {
                        fn step(&self, n: u32) -> u32 {
                            if n == 0 {
                                0
                            } else {
                                A.step(n - 1)
                            }
                        }
                    }
                }

                pub fn helper() -> u32 {
                    0
                }
            }
        }

        fn main() {}
    }

    // A macro's tokens are opaque, so the path cannot be lifted. Left alone it named the module's
    // own `helper`, and silently returned 1 instead of 100. Outside a macro the same path works
    // (`super_value_paths` in `tests/ranked_support_regressions.rs`).
    #[subcrate(
        ::decycle,
        should_error = "decycle: a `super::`/`self::`-rooted path inside a macro invocation is not supported in a #[decycle] impl body",
        should_error = "decycle re-emits this impl inside a generated helper module, where the path would silently name a different item — and a macro's tokens cannot be rewritten safely. Use a `crate::`-rooted path instead, or bind the item to a name outside the macro first.",
        should_error = "overflow evaluating the requirement `A: Tr`",
        should_error = "overflow evaluating the requirement `B: Tr`",
        should_spanned = "super"
    )]
    mod super_path_in_macro {
        use decycle::decycle;

        pub fn helper() -> usize {
            100
        }

        #[decycle]
        mod m {
            #[decycle]
            pub trait Tr {
                fn f(&self) -> usize;
            }

            pub fn helper() -> usize {
                1
            }

            pub struct A(pub Box<B>);
            pub struct B(pub Option<Box<A>>);

            impl Tr for A
            where
                B: Tr,
            {
                fn f(&self) -> usize {
                    assert_eq!(super::helper(), 100);
                    self.0.f()
                }
            }

            impl Tr for B
            where
                A: Tr,
            {
                fn f(&self) -> usize {
                    self.0.as_ref().map(|a| a.f()).unwrap_or(0)
                }
            }
        }

        fn main() {}
    }

    // `LiftRelative` never sees a `use` (syn gives a `UseTree`, not a `Path`), and no `use` path
    // can start at the generated alias module. Left alone, the import silently named the module's
    // own `helper`.
    #[subcrate(
        ::decycle,
        should_error = "decycle: a `use super::…;` / `use self::…;` inside a #[decycle] impl body is not supported",
        should_error = "decycle re-emits this impl inside a generated helper module, where the import would silently resolve against a different module. Use a `crate::`-rooted import instead, or move it out to the module level.",
        should_error = "overflow evaluating the requirement `A: Tr`",
        should_error = "overflow evaluating the requirement `B: Tr`",
        should_spanned = "super"
    )]
    mod super_use_in_impl_body {
        use decycle::decycle;

        pub fn helper() -> usize {
            100
        }

        #[decycle]
        mod m {
            #[decycle]
            pub trait Tr {
                fn f(&self) -> usize;
            }

            pub fn helper() -> usize {
                1
            }

            pub struct A(pub Box<B>);
            pub struct B(pub Option<Box<A>>);

            impl Tr for A
            where
                B: Tr,
            {
                fn f(&self) -> usize {
                    use super::helper;
                    helper() + self.0.f()
                }
            }

            impl Tr for B
            where
                A: Tr,
            {
                fn f(&self) -> usize {
                    self.0.as_ref().map(|a| a.f()).unwrap_or(0)
                }
            }
        }

        fn main() {}
    }
}

/// `#[decycle] use` of announced traits.
mod uses {
    use subcrate::subcrate;

    // Reported at the `use`, in the user's crate, not at the definition, which may be in another
    // crate.
    #[subcrate(::decycle, should_error = "#[decycle] use: `NotTrait!` is not a trait")]
    mod decycle_use_not_a_trait {
        pub mod d {
            #[decycle::announce::announce(announce = ::decycle::announce)]
            pub struct NotTrait(pub u8);
        }

        #[decycle::decycle]
        mod m {
            #[decycle]
            use crate::d::NotTrait;

            pub struct A;
        }

        fn main() {}
    }

    // announce does not report what a `repeater` cannot carry (here the relative path `Base`) at
    // the definition. It keeps it as an error in the trait's table, and `#[decycle] use` reports
    // it.
    #[subcrate(
        ::decycle,
        should_error = "`Base` is a trait path, and a Repeater carries types only",
        should_error = "write `Base` with an absolute path (`crate::Base` for this crate, `::other::Base` for another crate)",
        should_spanned = "Base"
    )]
    mod decycle_use_repeater_error {
        decycle::announce::define_repeater!(crate::__repeater);

        pub mod d {
            pub trait Base {}

            #[decycle::announce::announce(announce = ::decycle::announce, repeater = crate::__repeater)]
            pub trait Tr<T: Base> {
                fn tr(&self, t: T, depth: usize) -> usize;
            }
        }

        #[decycle::decycle]
        mod m {
            #[decycle]
            use crate::d::Tr;

            pub struct A;
            impl Tr<u8> for A {
                fn tr(&self, _t: u8, depth: usize) -> usize {
                    depth
                }
            }
        }

        fn main() {}
    }

    // Name each trait instead: `#[decycle] use path::Trait;`.
    #[subcrate(
        ::decycle,
        should_error = "glob is not supported in #[decycle] use",
        should_spanned = "*"
    )]
    mod ranked_glob_use {
        use decycle::decycle;

        mod ext {
            pub trait Ev {
                fn ev(&self) -> i64;
            }
        }

        #[decycle]
        mod m {
            #[decycle]
            use crate::ext::*;

            pub struct A;
            impl crate::ext::Ev for A {
                fn ev(&self) -> i64 {
                    0
                }
            }
        }

        fn main() {}
    }

    // The structural engine used to take nothing from it, silently.
    #[subcrate(
        ::decycle,
        should_error = "glob is not supported in #[decycle] use",
        should_spanned = "*"
    )]
    mod structural_glob_use {
        use decycle::decycle;

        mod ext {
            pub trait Ev {
                fn ev(&self) -> i64;
            }
        }

        #[decycle(wrap_types)]
        mod m {
            #[decycle]
            use crate::ext::*;

            pub struct A;
            impl crate::ext::Ev for A {
                fn ev(&self) -> i64 {
                    0
                }
            }
        }

        fn main() {}
    }

    // The errors come in source order, and the glob comes first. The growth pre-pass used to check
    // the traits' markers first, so the trait's "takes no arguments" error came instead.
    #[subcrate(
        ::decycle,
        should_error = "glob is not supported in #[decycle] use",
        should_error = "overflow evaluating the requirement `A: Tr`",
        should_error = "overflow evaluating the requirement `B: Tr`",
        should_spanned = "*"
    )]
    mod marker_args_after_glob_use {
        use decycle::decycle;

        mod ext {
            pub trait Ev {
                fn ev(&self) -> i64;
            }
        }

        #[decycle]
        mod m {
            #[decycle]
            use crate::ext::*;

            #[decycle(recurse_level = 3)]
            pub trait Tr {
                fn f(&self) -> u32;
            }

            pub struct A;
            pub struct B;

            impl Tr for A
            where
                B: Tr,
            {
                fn f(&self) -> u32 {
                    B.f() + 1
                }
            }

            impl Tr for B
            where
                A: Tr,
            {
                fn f(&self) -> u32 {
                    0
                }
            }
        }

        fn main() {}
    }

    // This used to fail with an unrelated E0275, with the cycle left unexpanded.
    #[subcrate(
        ::decycle,
        should_error = "#[decycle] use: the stand-in `Sz` is reached under a name other than `Size`, the trait it stands in for, and is not renamed",
        should_error = "the module's `impl Size for ..` is matched to the trait by name, so give the `use` that name: `#[decycle] use path::to::Sz as Size;` (the real trait must be in scope under that name too, unless the stand-in imports it)",
        should_error = "overflow evaluating the requirement `Node: Size`",
        should_error = "overflow evaluating the requirement `Leaf: Size`"
    )]
    mod mock_stand_in_name_mismatch {
        pub mod real {
            pub trait Size {
                fn size(&self) -> usize;
            }
        }

        pub mod stand {
            #[decycle::announce::announce(announce = ::decycle::announce, mock = crate::real::Size)]
            pub trait Sz {
                fn size(&self) -> usize;
            }
        }

        #[decycle::decycle]
        mod tree {
            use crate::real::Size;
            #[decycle]
            use crate::stand::Sz;

            pub struct Node(pub Vec<Leaf>);
            pub struct Leaf(pub Option<Box<Node>>);

            impl Size for Node
            where
                Leaf: Size,
            {
                fn size(&self) -> usize {
                    1 + self.0.iter().map(|l| l.size()).sum::<usize>()
                }
            }

            impl Size for Leaf
            where
                Node: Size,
            {
                fn size(&self) -> usize {
                    self.0.as_ref().map_or(1, |n| n.size())
                }
            }
        }

        fn main() {}
    }
}

/// Trait and method shapes the engines reject.
mod signatures {
    use subcrate::subcrate;

    // Without this check the symptom was a confusing E0308.
    #[subcrate(
        ::decycle,
        should_error = "decycle: `async fn` in method `ev` of #[decycle] trait `Ev` is not supported — its `impl Future` return is an opaque type, like a return-position `impl Trait`",
        should_error = "return a boxed future (`-> Pin<Box<dyn Future<Output = ..>>>`), or declare an associated type on the trait and return it",
        should_error = "overflow evaluating the requirement `A: Ev`",
        should_error = "overflow evaluating the requirement `B: Ev`",
        should_spanned = "async"
    )]
    mod async_fn_ranked {
        use decycle::decycle;

        #[decycle]
        mod m {
            #[decycle]
            pub trait Ev {
                async fn ev(&self, depth: u64) -> u64;
            }
            pub struct A;
            pub struct B;
            impl Ev for A
            where
                B: Ev,
            {
                async fn ev(&self, depth: u64) -> u64 {
                    if depth == 0 {
                        0
                    } else {
                        B.ev(depth - 1).await
                    }
                }
            }
            impl Ev for B
            where
                A: Ev,
            {
                async fn ev(&self, depth: u64) -> u64 {
                    A.ev(depth).await
                }
            }
        }

        fn main() {}
    }

    // The trait is announced, not defined in the module, so the error is at the impl's `async fn`.
    // With `decycle::check` on the trait it is at the definition instead (`check_async_fn`).
    #[subcrate(
        ::decycle,
        should_error = "decycle: `async fn` in method `ev` of a #[decycle] cycle is not supported — its `impl Future` return can't be threaded through the rank rewrite",
        should_error = "return a boxed future (`-> Pin<Box<dyn Future<Output = ..>>>`) instead",
        should_error = "overflow evaluating the requirement `A: Ev`",
        should_error = "overflow evaluating the requirement `B: Ev`",
        should_spanned = "async"
    )]
    mod async_fn_ranked_announced {
        #[decycle::announce::announce(announce = ::decycle::announce)]
        pub trait Ev {
            async fn ev(&self, depth: u64) -> u64;
        }

        #[decycle::decycle]
        mod m {
            #[decycle]
            use crate::Ev;

            pub struct A;
            pub struct B;
            impl Ev for A
            where
                B: Ev,
            {
                async fn ev(&self, depth: u64) -> u64 {
                    if depth == 0 {
                        0
                    } else {
                        B.ev(depth - 1).await
                    }
                }
            }
            impl Ev for B
            where
                A: Ev,
            {
                async fn ev(&self, depth: u64) -> u64 {
                    A.ev(depth).await
                }
            }
        }

        fn main() {}
    }

    // Without this check the dispatch would `transmute_copy` an unpolled future: silent UB when its
    // size happens to match the return type's.
    #[subcrate(
        ::decycle,
        should_error = "#[decycle(wrap_types)]: `async fn` is not supported — the returned future is an opaque type the layout cast cannot reinterpret. Return a boxed future (`-> Pin<Box<dyn Future<Output = ..>>>`) instead.",
        should_error = "cannot find attribute `decycle` in this scope",
        should_error = "overflow evaluating the requirement `A: Ev`",
        should_spanned = "async"
    )]
    mod async_fn_structural {
        use decycle::decycle;

        #[decycle(wrap_types)]
        mod m {
            #[decycle]
            pub trait Ev {
                async fn ev(&self, depth: u64) -> u64;
            }
            pub struct A;
            impl Ev for A
            where
                A: Ev,
            {
                async fn ev(&self, depth: u64) -> u64 {
                    if depth == 0 {
                        0
                    } else {
                        self.ev(depth - 1).await
                    }
                }
            }
        }

        fn main() {}
    }

    // The re-entry fn-pointer type `fn(..) -> impl Trait` cannot be named (E0562). With
    // `support_infinite_cycle = false` it is rejected the same way
    // (`ranked_impl_trait_return_bounded`).
    #[subcrate(
        ::decycle,
        should_error = "decycle: return-position `impl Trait` in method `ca` of #[decycle] trait `Ca` is not supported",
        should_error = "declare an associated type on the trait and return it instead (e.g. `type Output; fn m(&self) -> Self::Output`)",
        should_error = "overflow evaluating the requirement `A: Ca`",
        should_error = "overflow evaluating the requirement `B: Cb`",
        should_spanned = "-> impl Iterator<Item = u8>"
    )]
    mod ranked_impl_trait_return {
        use decycle::decycle;

        #[decycle]
        mod m {
            #[decycle]
            pub trait Ca {
                fn ca(&self, n: usize) -> impl Iterator<Item = u8>;
            }
            #[decycle]
            pub trait Cb {
                fn cb(&self, n: usize) -> usize;
            }
            pub struct A;
            pub struct B;
            impl Ca for A
            where
                B: Cb,
            {
                fn ca(&self, n: usize) -> impl Iterator<Item = u8> {
                    let _ = B.cb(n);
                    ::core::iter::once(0u8)
                }
            }
            impl Cb for B
            where
                A: Ca,
            {
                fn cb(&self, n: usize) -> usize {
                    n
                }
            }
        }

        fn main() {}
    }

    // Bounded mode used to allow it when the floor's diverging body let the hidden type infer `()`.
    // That fragile special case is gone.
    #[subcrate(
        ::decycle,
        should_error = "decycle: return-position `impl Trait` in method `ca` of #[decycle] trait `Ca` is not supported",
        should_error = "declare an associated type on the trait and return it instead (e.g. `type Output; fn m(&self) -> Self::Output`)",
        should_error = "overflow evaluating the requirement `A: Ca`",
        should_error = "overflow evaluating the requirement `B: Cb`",
        should_spanned = "-> impl std::fmt::Debug"
    )]
    mod ranked_impl_trait_return_bounded {
        use decycle::decycle;

        #[decycle(support_infinite_cycle = false)]
        mod m {
            #[decycle]
            pub trait Ca {
                fn ca(&self, n: usize) -> impl std::fmt::Debug;
            }
            #[decycle]
            pub trait Cb {
                fn cb(&self, n: usize) -> usize;
            }
            pub struct A;
            pub struct B;
            impl Ca for A
            where
                B: Cb,
            {
                fn ca(&self, n: usize) -> impl std::fmt::Debug {
                    B.cb(n)
                }
            }
            impl Cb for B
            where
                A: Ca,
            {
                fn cb(&self, n: usize) -> usize {
                    n
                }
            }
        }

        fn main() {
            use m::Ca;
            let _ = m::A.ca(3);
        }
    }

    #[subcrate(
        ::decycle,
        should_error = "#[decycle(wrap_types)]: return-position `impl Trait` is not supported — an opaque return type the layout cast cannot reinterpret. Declare an associated type and return it instead (e.g. `type Output; fn m(&self) -> Self::Output`), or return a concrete/boxed type.",
        should_error = "cannot find attribute `decycle` in this scope",
        should_error = "overflow evaluating the requirement `A: Ev`",
        should_spanned = "-> impl std::fmt::Debug"
    )]
    mod structural_impl_trait_return {
        use decycle::decycle;

        #[decycle(wrap_types)]
        mod m {
            #[decycle]
            pub trait Ev {
                fn ev(&self) -> impl std::fmt::Debug;
            }
            pub struct A;
            impl Ev for A
            where
                A: Ev,
            {
                fn ev(&self) -> impl std::fmt::Debug {
                    0i64
                }
            }
        }

        fn main() {}
    }

    // A const parameter has one more reason: `fingerprint_expr` matches the declared const
    // parameters to the written arguments by position, so an omitted one would silently drop out of
    // the registry key.
    #[subcrate(
        ::decycle,
        should_error = "decycle: generic parameter `N` of #[decycle] trait `Ca` cannot have a default",
        should_error = "decycle re-spells every use of `Ca` with a synthesized rank argument inserted into the argument list the user WROTE, so each use site has to spell every parameter; a default lets a use site leave `N` out, and that expands to a rank-lowered path with too few arguments. Drop the `= 4` and write `N` at every use site.",
        should_error = "overflow evaluating the requirement `A: Ca`",
        should_error = "overflow evaluating the requirement `B: Cb`",
        should_spanned = "const N: usize = 4"
    )]
    mod ranked_trait_default_const_param {
        #[decycle::decycle]
        mod m {
            #[decycle]
            pub trait Ca<const N: usize = 4> {
                fn ca(&self, n: usize) -> usize;
            }
            #[decycle]
            pub trait Cb {
                fn cb(&self, n: usize) -> usize;
            }
            pub struct A;
            pub struct B;
            impl Ca<4> for A
            where
                B: Cb,
            {
                fn ca(&self, n: usize) -> usize {
                    if n == 0 {
                        0
                    } else {
                        B.cb(n - 1) + 1
                    }
                }
            }
            impl Cb for B
            where
                A: Ca<4>,
            {
                fn cb(&self, n: usize) -> usize {
                    if n == 0 {
                        0
                    } else {
                        A.ca(n - 1) + 1
                    }
                }
            }
        }

        fn main() {}
    }

    // This used to end in a cascade of E0107 errors that named decycle's generated items (`__Mk`,
    // `__Fp`, ..).
    #[subcrate(
        ::decycle,
        should_error = "decycle: generic parameter `T` of #[decycle] trait `Ca` cannot have a default",
        should_error = "decycle re-spells every use of `Ca` with a synthesized rank argument inserted into the argument list the user WROTE, so each use site has to spell every parameter; a default lets a use site leave `T` out, and that expands to a rank-lowered path with too few arguments. Drop the `= u8` and write `T` at every use site.",
        should_error = "overflow evaluating the requirement `A: Ca`",
        should_error = "overflow evaluating the requirement `B: Cb`",
        should_spanned = "T = u8"
    )]
    mod ranked_trait_default_type_param {
        #[decycle::decycle]
        mod m {
            #[decycle]
            pub trait Ca<T = u8> {
                fn ca(&self, t: T, n: usize) -> usize;
            }
            #[decycle]
            pub trait Cb {
                fn cb(&self, n: usize) -> usize;
            }
            pub struct A;
            pub struct B;
            impl Ca for A
            where
                B: Cb,
            {
                fn ca(&self, _t: u8, n: usize) -> usize {
                    if n == 0 {
                        0
                    } else {
                        B.cb(n - 1) + 1
                    }
                }
            }
            impl Cb for B
            where
                A: Ca,
            {
                fn cb(&self, n: usize) -> usize {
                    if n == 0 {
                        0
                    } else {
                        A.ca(0u8, n - 1) + 1
                    }
                }
            }
        }

        fn main() {}
    }

    // decycle cannot keep its generated copies of the method in step with the original under `cfg`.
    // A `#[cfg]` on an extra method, not of the trait, is fine.
    //
    // Clippy reads the case's code in this file too, before `#[subcrate]` takes it.
    #[allow(clippy::non_minimal_cfg)]
    #[subcrate(
        ::decycle,
        should_error = "decycle: `#[cfg]`/`#[cfg_attr]` on trait method `ev` inside a #[decycle] cycle is not supported",
        should_error = "gate the whole `impl` or type with the `#[cfg]` instead of the individual method",
        should_error = "overflow evaluating the requirement `L: Ev`",
        should_error = "overflow evaluating the requirement `R: Ev`"
    )]
    mod cfg_on_trait_method {
        use decycle::decycle;

        #[decycle]
        mod m {
            #[decycle]
            pub trait Ev {
                fn ev(&self) -> i64;
            }
            pub struct L;
            pub struct R;
            impl Ev for L
            where
                R: Ev,
            {
                #[cfg(all())]
                fn ev(&self) -> i64 {
                    1
                }
            }
            impl Ev for R
            where
                L: Ev,
            {
                fn ev(&self) -> i64 {
                    2
                }
            }
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        should_error = "decycle: `#[track_caller]` on method `ev` in an unbounded #[decycle] cycle is not supported — the re-entry fn-pointer indirection loses the caller location past the recursion floor",
        should_error = "use `#[decycle(wrap_types)]`, or set `support_infinite_cycle = false`",
        should_error = "overflow evaluating the requirement `L: Ev`",
        should_error = "overflow evaluating the requirement `R: Ev`",
        should_spanned = "#[track_caller]"
    )]
    mod track_caller_unbounded {
        use decycle::decycle;

        #[decycle]
        mod m {
            #[decycle]
            pub trait Ev {
                fn ev(&self);
            }
            pub struct L;
            pub struct R;
            impl Ev for L
            where
                R: Ev,
            {
                #[track_caller]
                fn ev(&self) {}
            }
            impl Ev for R
            where
                L: Ev,
            {
                fn ev(&self) {}
            }
        }

        fn main() {}
    }

    // The ranked path has no room for the rank argument next to `(usize) -> usize`. The rank used
    // to be dropped silently, which gave a broken `CbRanked<(usize,), Output = usize>` and
    // confusing errors.
    #[subcrate(
        ::decycle,
        should_error = "unsupported parenthesized generic arguments on a #[decycle] trait",
        should_error = "parenthetical notation is only stable when used with `Fn`-family traits",
        should_error = "trait takes 0 generic arguments but 1 generic argument was supplied",
        should_error = "associated type `Output` not found for `Cb`",
        should_error = "overflow evaluating the requirement `A: Ca`",
        should_error = "overflow evaluating the requirement `B: Cb`",
        should_spanned = "(usize) -> usize"
    )]
    mod fn_sugar_bound {
        #[decycle::decycle]
        mod m {
            #[decycle]
            pub trait Ca {
                fn ca(&self, n: usize) -> usize;
            }
            #[decycle]
            pub trait Cb {
                fn cb(&self, n: usize) -> usize;
            }
            pub struct A;
            pub struct B;
            impl Ca for A
            where
                B: Cb(usize) -> usize,
            {
                fn ca(&self, n: usize) -> usize {
                    if n == 0 {
                        0
                    } else {
                        B.cb(n - 1) + 1
                    }
                }
            }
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
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        should_error = "associated-type constraints in #[decycle] impl where-clauses are only supported on `Self` or the impl's own type parameters",
        should_error = "use `Self` or one of this `impl`'s own type parameters, such as `T`",
        should_spanned = "MyTrait<'b, MyTrait = T, T = T>"
    )]
    mod bad_bounds {
        use decycle::decycle;

        #[allow(dead_code)]
        #[decycle::announce::announce(announce = ::decycle::announce)]
        pub trait MyTrait<'a> {
            type MyTrait;
            type T;
            fn f<'b>(&'a self, _: &'b [u8]) -> usize {
                0
            }
        }

        impl MyTrait<'static> for () {
            type MyTrait = ();
            type T = ();
        }

        #[decycle]
        mod m {
            #[decycle]
            use super::MyTrait;

            #[derive(Default)]
            pub struct MyStruct<'a, 'b, const N: usize, T> {
                _marker: ::core::marker::PhantomData<(&'a T, &'b [(); N])>,
            }

            impl<'a, 'b, const N: usize, T> MyTrait<'a> for MyStruct<'a, 'b, N, T>
            where
                (): MyTrait<'b, MyTrait = T, T = T>,
                MyStruct<'a, 'b, N, ()>: Clone,
            {
                type MyTrait = T;
                type T = T;
                fn f<'c>(&'a self, i: &'c [u8]) -> usize {
                    <() as MyTrait<'b>>::f(&(), i)
                }
            }
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        should_error = "infinite recursive definition: `type Assoc = ...` referencing `Self` with #[decycle] trait bound",
        should_error = "associated type `Assoc` has a bound on a #[decycle] trait, and this assignment references `Self`, creating a cycle in the ranking mechanism",
        should_error = "overflow evaluating the requirement `S: Bar`",
        should_spanned = "Self"
    )]
    mod assoc_type_self {
        #[decycle::decycle]
        mod m {
            #[decycle]
            trait Foo {
                type Assoc: Foo;
            }

            #[decycle]
            trait Bar {}

            struct S;

            impl Foo for S
            where
                S: Bar,
            {
                type Assoc = Self;
            }

            impl Bar for S where S: Foo {}
        }

        fn main() {}
    }

    // L-m4: the check used to catch only a bare `type Assoc = Self;`, but `Self` anywhere in the
    // type (`Box<Self>`, `(Self,)`, ..) makes the same infinite definition.
    #[subcrate(
        ::decycle,
        should_error = "infinite recursive definition: `type Assoc = ...` referencing `Self` with #[decycle] trait bound",
        should_error = "associated type `Assoc` has a bound on a #[decycle] trait, and this assignment references `Self`, creating a cycle in the ranking mechanism",
        should_error = "the trait bound `std::boxed::Box<A>: m::Loop` is not satisfied",
        should_error = "overflow evaluating the requirement `A: m::Loop`",
        should_spanned = "Box<Self>"
    )]
    mod assoc_type_box_self {
        #[decycle::decycle]
        mod m {
            #[decycle]
            pub trait Loop {
                type Assoc: Loop;
                fn step(&self, n: u32) -> u32;
            }

            pub struct A;
            pub struct B;

            impl Loop for A
            where
                B: Loop,
            {
                type Assoc = Box<Self>;
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        B.step(n - 1) + 1
                    }
                }
            }

            impl Loop for B
            where
                A: Loop,
            {
                type Assoc = B;
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        A.step(n - 1) + 1
                    }
                }
            }
        }

        fn main() {}
    }

    // This pins the advice too: the message used to suggest a generic `F: FnMut(&Self)`, which this
    // engine rejects as well (`structural_method_generic_self_bound`).
    #[subcrate(
        ::decycle,
        should_error = "#[decycle(wrap_types)]: only `&dyn Fn(..)` trait objects mentioning `Self` can be forwarded. `FnMut`/`FnOnce`, additional bounds such as `+ Send`, and user traits mentioning `Self` would need a vtable for a trait that does not exist after `Self` is substituted. Take a `&dyn Fn(&Self)` (rebuilt by coercion) or a `fn(&Self)` pointer instead — a method-level generic parameter does NOT work here, because its bound would mention `Self` and this engine emits the method on two different `Self` types. (The `unroll_traits` engine, `#[decycle]`, supports the generic form.)",
        should_error = "cannot find attribute `decycle` in this scope",
        should_error = "overflow evaluating the requirement `A: Vis`"
    )]
    mod structural_dyn_fnmut_self_arg {
        use decycle::decycle;

        #[decycle(wrap_types)]
        mod m {
            #[decycle]
            pub trait Vis {
                fn apply(&self, f: &dyn FnMut(&Self)) -> i64;
            }
            pub struct A(pub i64);
            impl Vis for A
            where
                A: Vis,
            {
                fn apply(&self, _f: &dyn FnMut(&Self)) -> i64 {
                    self.0
                }
            }
        }

        fn main() {}
    }

    // The ranked engine supports this form.
    #[subcrate(
        ::decycle,
        should_error = "#[decycle(wrap_types)]: an argument-position `impl Trait` that mentions `Self` (e.g. `impl Fn(&Self)`) is not supported — its cast target is unnameable. Use a concrete form the layout cast can reinterpret: `fn(&Self)` or `&dyn Fn(&Self)`.",
        should_error = "cannot find attribute `decycle` in this scope",
        should_error = "overflow evaluating the requirement `A: Tr`",
        should_spanned = "impl Fn(&Self) -> i64"
    )]
    mod structural_impl_fn_self_arg {
        use decycle::decycle;

        #[decycle(wrap_types)]
        mod m {
            #[decycle]
            pub trait Tr {
                fn apply(&self, f: impl Fn(&Self) -> i64) -> i64;
            }
            pub struct A(pub i64);
            impl Tr for A
            where
                A: Tr,
            {
                fn apply(&self, f: impl Fn(&Self) -> i64) -> i64 {
                    f(self)
                }
            }
        }

        fn main() {}
    }

    // Only references, pointers, arrays, slices and tuples used to be searched, so an `impl Trait`
    // in a generic argument was missed.
    #[subcrate(
        ::decycle,
        should_error = "#[decycle(wrap_types)]: an argument-position `impl Trait` that mentions `Self` (e.g. `impl Fn(&Self)`) is not supported — its cast target is unnameable. Use a concrete form the layout cast can reinterpret: `fn(&Self)` or `&dyn Fn(&Self)`.",
        should_error = "cannot find attribute `decycle` in this scope",
        should_error = "overflow evaluating the requirement `A: Tr`",
        should_error = "overflow evaluating the requirement `B: Tr`",
        should_spanned = "Option<impl Fn(&Self) -> u32>"
    )]
    mod structural_nested_impl_trait_self_arg {
        use decycle::decycle;

        #[decycle(wrap_types)]
        mod m {
            #[decycle]
            pub trait Tr {
                fn visit(&self, f: Option<impl Fn(&Self) -> u32>) -> u32;
            }

            pub struct A;
            pub struct B;

            impl Tr for A
            where
                B: Tr,
            {
                fn visit(&self, f: Option<impl Fn(&Self) -> u32>) -> u32 {
                    f.map_or(0, |f| f(self))
                }
            }

            impl Tr for B
            where
                A: Tr,
            {
                fn visit(&self, f: Option<impl Fn(&Self) -> u32>) -> u32 {
                    f.map_or(1, |f| f(self))
                }
            }
        }

        fn main() {}
    }

    // Before this check it gave three E0277 errors that named generated types (`__DecycleBody_..`,
    // `__ATerm_..`). The forms the help names are tested in `tests/structural_fix_regressions.rs`.
    #[subcrate(
        ::decycle,
        should_error = "#[decycle(wrap_types)]: a method-level generic bound that mentions `Self` (e.g. `F: Fn(&Self)`) is not supported — the method is emitted both on the generated terminator (where `Self` is the terminator type) and, as the body holder, for the natural type, so one `F` would have to satisfy the bound at both. Take a concrete form the layout cast can reinterpret instead: `fn(&Self)` or `&dyn Fn(&Self)` (or use the `unroll_traits` engine, `#[decycle]`, which supports the generic form).",
        should_error = "cannot find attribute `decycle` in this scope",
        should_error = "overflow evaluating the requirement `A: Vis`",
        should_spanned = "F: Fn(&Self) -> i64",
        should_not_error = "E0277"
    )]
    mod structural_method_generic_self_bound {
        use decycle::decycle;

        #[decycle(wrap_types)]
        mod m {
            #[decycle]
            pub trait Vis {
                fn apply<F: Fn(&Self) -> i64>(&self, f: F) -> i64;
            }
            pub struct A(pub i64);
            impl Vis for A
            where
                A: Vis,
            {
                fn apply<F: Fn(&Self) -> i64>(&self, f: F) -> i64 {
                    f(self)
                }
            }
        }

        fn main() {}
    }

    // The `where` form of `structural_method_generic_self_bound`, and an impl that writes the bound
    // concretely (`F: Fn(&A)`) where only the trait's declaration mentions `Self`. `keep` has
    // `where Self: Sized`, which is allowed; it is here so that the check has to walk past it.
    #[subcrate(
        ::decycle,
        should_error = "#[decycle(wrap_types)]: a method-level generic bound that mentions `Self` (e.g. `F: Fn(&Self)`) is not supported — the method is emitted both on the generated terminator (where `Self` is the terminator type) and, as the body holder, for the natural type, so one `F` would have to satisfy the bound at both. Take a concrete form the layout cast can reinterpret instead: `fn(&Self)` or `&dyn Fn(&Self)` (or use the `unroll_traits` engine, `#[decycle]`, which supports the generic form).",
        should_error = "cannot find attribute `decycle` in this scope",
        should_error = "overflow evaluating the requirement `A: Vis`",
        should_spanned = "F: Fn(&Self) -> i64"
    )]
    mod structural_method_where_self_bound {
        use decycle::decycle;

        #[decycle(wrap_types)]
        mod m {
            #[decycle]
            pub trait Vis {
                fn apply<F>(&self, f: F) -> i64
                where
                    F: Fn(&Self) -> i64;
                fn keep(&self) -> i64
                where
                    Self: Sized;
            }
            pub struct A(pub i64);
            impl Vis for A
            where
                A: Vis,
            {
                // Spelled concretely: legal Rust here, unprovable on the terminator.
                fn apply<F>(&self, f: F) -> i64
                where
                    F: Fn(&A) -> i64,
                {
                    f(self)
                }
                fn keep(&self) -> i64
                where
                    Self: Sized,
                {
                    self.0
                }
            }
        }

        fn main() {}
    }

    // The check used to skip the generics of an associated-type binding.
    #[subcrate(
        ::decycle,
        should_error = "#[decycle(wrap_types)]: a method-level generic bound that mentions `Self` (e.g. `F: Fn(&Self)`) is not supported — the method is emitted both on the generated terminator (where `Self` is the terminator type) and, as the body holder, for the natural type, so one `F` would have to satisfy the bound at both. Take a concrete form the layout cast can reinterpret instead: `fn(&Self)` or `&dyn Fn(&Self)` (or use the `unroll_traits` engine, `#[decycle]`, which supports the generic form).",
        should_error = "cannot find attribute `decycle` in this scope",
        should_error = "overflow evaluating the requirement `A: Tr`",
        should_error = "overflow evaluating the requirement `B: Tr`",
        should_spanned = "F: Fam<Assoc<Self> = u8>"
    )]
    mod structural_method_gat_binding_self_bound {
        use decycle::decycle;

        pub trait Fam {
            type Assoc<T: ?Sized>;
        }

        #[decycle(wrap_types)]
        mod m {
            use super::Fam;

            #[decycle]
            pub trait Tr {
                fn gat<F: Fam<Assoc<Self> = u8>>(&self, f: F) -> u8;
            }

            pub struct A;
            pub struct B;

            impl Tr for A
            where
                B: Tr,
            {
                fn gat<F: Fam<Assoc<Self> = u8>>(&self, _f: F) -> u8 {
                    1
                }
            }

            impl Tr for B
            where
                A: Tr,
            {
                fn gat<F: Fam<Assoc<Self> = u8>>(&self, _f: F) -> u8 {
                    2
                }
            }
        }

        fn main() {}
    }

    // With the trait declared in the module, decycle fixes this up silently
    // (`tests/structural_fix_regressions.rs`). For an imported trait it used to be E0053, whose
    // help told the user to write `&__ATerm_..`.
    #[subcrate(
        ::decycle,
        should_error = "#[decycle(wrap_types)]: this signature spells the concrete self type `A` where the trait's declaration may say `Self`, and the trait is `use`-imported so decycle cannot check which it is. Spell `Self` here (the two mean the same inside this impl, but only `Self` carries over to the generated terminator impl), or move the trait declaration into this module.",
        should_error = "cannot find attribute `decycle` in this scope",
        should_error = "overflow evaluating the requirement `A: Vis`",
        should_spanned = "&A"
    )]
    mod structural_imported_trait_concrete_self {
        use decycle::decycle;

        mod outer {
            pub trait Vis {
                fn merge(&self, other: &Self) -> i64;
            }
        }

        #[decycle(wrap_types)]
        mod m {
            #[decycle]
            use super::outer::Vis;

            pub struct A(pub i64);
            impl Vis for A
            where
                A: Vis,
            {
                fn merge(&self, other: &A) -> i64 {
                    self.0 + other.0
                }
            }
        }

        fn main() {}
    }

    // The floor's copy of the method used to re-spell `Self` at the macro's call site, so one E0277
    // pointed at `#[decycle]` and suggested `&#[decycle]`.
    #[subcrate(
        ::decycle,
        should_error = "the size for values of type `str` cannot be known at compilation time",
        should_spanned = "Self",
        should_not_error = "&#[decycle]"
    )]
    mod ranked_self_span_unsized {
        use decycle::decycle;

        #[decycle]
        mod m {
            #[decycle]
            pub trait Tr {
                fn take(&self, other: Self) -> u32;
            }

            pub struct B;

            impl Tr for str
            where
                B: Tr,
            {
                fn take(&self, other: Self) -> u32 {
                    other.len() as u32
                }
            }

            impl Tr for B
            where
                str: Tr,
            {
                fn take(&self, _other: Self) -> u32 {
                    0
                }
            }
        }

        fn main() {}
    }
}

/// Names spelled by a path opt out of the cycle; wrappers and peeled bounds.
mod opt_out {
    use subcrate::subcrate;

    // A bound spelled by a path opts out even with `module = path`, which only re-spells the bare
    // names after the cycle is solved. `module` proves that `crate::m::B` is this module's `B`, so
    // the error is decycle's, not rustc's E0275 on `LoopRanked`.
    #[subcrate(
        ::decycle,
        should_error = "decycle: `crate::m::B` names `B` of this module by its path, so this bound is left as written, but `B`'s impl of `Loop` leads back to this impl (`A` → `B` → `A`): rustc cannot prove that cycle (E0275)",
        should_error = "write `B` to make the bound part of the cycle decycle breaks",
        should_spanned = "crate::m::B",
        should_not_error = "LoopRanked"
    )]
    mod module_absolute_bound {
        #[decycle::decycle(module = crate::m)]
        mod m {
            #[decycle]
            pub trait Loop {
                fn step(&self, n: u32) -> u32;
            }

            pub struct A;
            pub struct B;

            impl Loop for A
            where
                crate::m::B: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    n
                }
            }

            impl Loop for B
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

    // The module implements `Loop` for `(X, Y)`, so the peel keeps `crate::m::C: Loop` next to the
    // edge `B: Loop`, and that kept bound opts out.
    #[subcrate(
        ::decycle,
        should_error = "decycle: `crate::m::C` names `C` of this module by its path, so this bound is left as written, but `C`'s impl of `Loop` leads back to this impl (`A` → `C` → `A`): rustc cannot prove that cycle (E0275)",
        should_error = "write `C` to make the bound part of the cycle decycle breaks",
        should_spanned = "crate::m::C"
    )]
    mod module_absolute_bound_own_wrapper {
        #[decycle::decycle(module = crate::m)]
        pub mod m {
            #[decycle]
            pub trait Loop {
                fn step(&self, n: u32) -> u32;
            }
            pub struct A;
            pub struct B;
            pub struct C;
            impl<X: Loop, Y: Loop> Loop for (X, Y) {
                fn step(&self, n: u32) -> u32 {
                    self.0.step(n) + self.1.step(n)
                }
            }
            impl Loop for A
            where
                (B, crate::m::C): Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        (B, C).step(n - 1) + 1
                    }
                }
            }
            impl Loop for B
            where
                A: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    A.step(n)
                }
            }
            impl Loop for C
            where
                A: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    A.step(n)
                }
            }
        }

        fn main() {
            use m::Loop;
            assert_eq!(m::A.step(3), 7);
        }
    }

    // The module does not implement the tuple, so the bound is re-targeted at `B` alone and nothing
    // bounds `C`. The body's call on `C` must then be ambiguous (E0283), not a panic at run time
    // past the floor. Writing `C` bare makes it part of the cycle.
    #[subcrate(
        ::decycle,
        should_error = "type annotations needed",
        should_error = "multiple `impl`s satisfying `C: ranked_traits"
    )]
    mod module_absolute_bound_peeled {
        #[decycle::decycle(module = crate::m)]
        pub mod m {
            #[decycle]
            pub trait Loop {
                fn step(&self, n: u32) -> u32;
            }
            pub struct A;
            pub struct B;
            pub struct C;
            impl Loop for A
            where
                (B, crate::m::C): Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        B.step(n - 1) + C.step(n - 1) + 1
                    }
                }
            }
            impl Loop for B
            where
                A: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    A.step(n)
                }
            }
            impl Loop for C
            where
                A: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    A.step(n)
                }
            }
        }

        fn main() {
            use m::Loop;
            assert_eq!(m::A.step(3), 7);
        }
    }

    // Not reported: `crate::m::Leaf`, whose impl does not lead back, and `D`'s bound, which reaches
    // a cycle that does not lead back to it.
    #[subcrate(
        ::decycle,
        should_error = "decycle: `crate::m::B` names `B` of this module by its path, so this bound is left as written, but `B`'s impl of `Loop` leads back to this impl (`A` → `B` → `A`): rustc cannot prove that cycle (E0275)",
        should_error = "write `B` to make the bound part of the cycle decycle breaks",
        should_error = "decycle: `crate::m::A` names `A` of this module by its path, so this bound is left as written, but `A`'s impl of `Loop` leads back to this impl (`B` → `A` → `B`): rustc cannot prove that cycle (E0275)",
        should_error = "write `A` to make the bound part of the cycle decycle breaks",
        should_error = "decycle: `crate::m::C` names `C` of this module by its path, so this bound is left as written, but it bounds `C`'s own impl of `Loop` (`C` → `C`): rustc cannot prove that cycle (E0275)",
        should_error = "write `C` to make the bound part of the cycle decycle breaks",
        should_spanned = "crate::m::B",
        should_spanned = "crate::m::A",
        should_spanned = "crate::m::C"
    )]
    mod module_absolute_bound_several {
        #[decycle::decycle(module = crate::m)]
        pub mod m {
            #[decycle]
            pub trait Loop {
                fn step(&self, n: u32) -> u32;
            }

            pub struct A;
            pub struct B;
            pub struct C;
            pub struct D;
            pub struct Leaf;

            impl Loop for A
            where
                crate::m::B: Loop,
                crate::m::Leaf: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    n
                }
            }

            impl Loop for B
            where
                crate::m::A: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    n
                }
            }

            impl Loop for C
            where
                crate::m::C: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    n
                }
            }

            impl Loop for D
            where
                crate::m::A: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    n
                }
            }

            impl Loop for Leaf {
                fn step(&self, n: u32) -> u32 {
                    n
                }
            }
        }

        fn main() {}
    }

    // Here the overflow is rustc's own error.
    #[subcrate(
        ::decycle,
        should_error = "overflow evaluating the requirement `A: m::Loop`",
        should_error = "overflow evaluating the requirement `B: m::Loop`"
    )]
    mod module_absolute_bound_structural {
        #[decycle::decycle(wrap_types, module = crate::m)]
        mod m {
            #[decycle]
            pub trait Loop {
                fn step(&self, n: u32) -> u32;
            }

            pub struct A;
            pub struct B;

            impl Loop for A
            where
                crate::m::B: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    n
                }
            }

            impl Loop for B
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

    // `super` is resolved against the module path (`crate::outer::m`), so `super::m::C` is reported
    // like `crate::outer::m::C`.
    #[subcrate(
        ::decycle,
        should_error = "decycle: `super::m::C` names `C` of this module by its path, so this bound is left as written, but `C`'s impl of `Loop` leads back to this impl (`A` → `C` → `A`): rustc cannot prove that cycle (E0275)",
        should_error = "write `C` to make the bound part of the cycle decycle breaks",
        should_spanned = "super::m::C"
    )]
    mod module_absolute_bound_super {
        pub mod outer {
            #[decycle::decycle(module = crate::outer::m)]
            pub mod m {
                #[decycle]
                pub trait Loop {
                    fn step(&self, n: u32) -> u32;
                }

                pub struct A;
                pub struct C;

                impl Loop for A
                where
                    super::m::C: Loop,
                {
                    fn step(&self, n: u32) -> u32 {
                        n
                    }
                }

                impl Loop for C
                where
                    A: Loop,
                {
                    fn step(&self, n: u32) -> u32 {
                        A.step(n)
                    }
                }
            }
        }

        fn main() {}
    }

    // A self type spelled by a path opts the impl out of the cycle, so the cycle overflows as it
    // would without `#[decycle]`.
    #[subcrate(
        ::decycle,
        should_error = "overflow evaluating the requirement `m::Term: m::Eval`",
        should_error = "overflow evaluating the requirement `m::Expr: m::Eval`"
    )]
    mod self_type_path {
        #[decycle::decycle]
        mod m {
            #[decycle]
            pub trait Eval {
                fn eval(&self) -> u32;
            }

            pub struct Expr;
            pub struct Term;

            impl Eval for Expr
            where
                Term: Eval,
            {
                fn eval(&self) -> u32 {
                    1
                }
            }

            impl Eval for crate::m::Term
            where
                Expr: Eval,
            {
                fn eval(&self) -> u32 {
                    2
                }
            }
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        should_error = "overflow evaluating the requirement `m::Expr: Eval`",
        should_error = "overflow evaluating the requirement `Term: Eval`"
    )]
    mod self_type_path_structural {
        #[decycle::decycle(wrap_types)]
        mod m {
            #[decycle]
            pub trait Eval {
                fn eval(&self) -> u32;
            }

            pub struct Expr;
            pub struct Term;

            impl Eval for Expr
            where
                Term: Eval,
            {
                fn eval(&self) -> u32 {
                    1
                }
            }

            impl Eval for crate::m::Term
            where
                Expr: Eval,
            {
                fn eval(&self) -> u32 {
                    2
                }
            }
        }

        fn main() {}
    }

    // A `#[decycle] use`d trait is in the cycle only under the name it is imported as. An impl that
    // names it by its path opts out, so the cycle overflows as it would without `#[decycle]`.
    #[subcrate(
        ::decycle,
        should_error = "overflow evaluating the requirement `m::A: Loop`",
        should_error = "overflow evaluating the requirement `B: Loop`"
    )]
    mod trait_path_impl {
        #[decycle::decycle]
        pub trait Loop {
            fn step(&self, n: u32) -> u32;
        }

        #[decycle::decycle]
        mod m {
            #[decycle]
            use super::Loop;

            pub struct A;
            pub struct B;

            impl super::Loop for A
            where
                B: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    n
                }
            }

            impl Loop for B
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
        should_error = "overflow evaluating the requirement `A: Loop`",
        should_error = "overflow evaluating the requirement `B: Loop`"
    )]
    mod trait_path_impl_structural {
        #[decycle::decycle]
        pub trait Loop {
            fn step(&self, n: u32) -> u32;
        }

        #[decycle::decycle(wrap_types)]
        mod m {
            #[decycle]
            use super::Loop;

            pub struct A;
            pub struct B;

            impl super::Loop for A
            where
                B: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    n
                }
            }

            impl Loop for B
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

    // As `trait_path_impl`, but a bound names the trait by its path.
    #[subcrate(
        ::decycle,
        should_error = "overflow evaluating the requirement `A: Loop`",
        should_error = "overflow evaluating the requirement `B: Loop`"
    )]
    mod trait_path_bound_structural {
        #[decycle::decycle]
        pub trait Loop {
            fn step(&self, n: u32) -> u32;
        }

        #[decycle::decycle(wrap_types)]
        mod m {
            #[decycle]
            use super::Loop;

            pub struct A;
            pub struct B;

            impl Loop for A
            where
                B: super::Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    n
                }
            }

            impl Loop for B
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

    // `::Ca` is a path (to a crate, since edition 2018), so it opts out, as in the structural
    // engine. The ranked engine used to read it as the bare `Ca`.
    #[subcrate(
        ::decycle,
        should_error = "cannot find crate `Ca` in the list of imported crates"
    )]
    mod ranked_leading_colon_bound {
        use decycle::decycle;

        #[decycle]
        mod m {
            #[decycle]
            pub trait Ca {
                fn ca(&self, n: usize) -> usize;
            }

            pub struct A;
            pub struct B;

            impl Ca for A
            where
                B: Ca,
            {
                fn ca(&self, n: usize) -> usize {
                    if n == 0 {
                        0
                    } else {
                        B.ca(n - 1) + 1
                    }
                }
            }

            impl Ca for B
            where
                A: ::Ca,
            {
                fn ca(&self, n: usize) -> usize {
                    if n == 0 {
                        0
                    } else {
                        A.ca(n - 1) + 1
                    }
                }
            }
        }

        fn main() {}
    }

    // `::Ca` is a path (to a crate, since edition 2018), so it opts out, as in the structural
    // engine. The ranked engine used to read it as the bare `Ca`.
    #[subcrate(
        ::decycle,
        should_error = "cannot find crate `Ca` in the list of imported crates",
        should_error = "the trait bound `m::B: m::Ca` is not satisfied"
    )]
    mod ranked_leading_colon_impl {
        use decycle::decycle;

        #[decycle]
        mod m {
            #[decycle]
            pub trait Ca {
                fn ca(&self, n: usize) -> usize;
            }

            pub struct A;
            pub struct B;

            impl Ca for A
            where
                B: Ca,
            {
                fn ca(&self, n: usize) -> usize {
                    if n == 0 {
                        0
                    } else {
                        B.ca(n - 1) + 1
                    }
                }
            }

            impl ::Ca for B
            where
                A: Ca,
            {
                fn ca(&self, n: usize) -> usize {
                    if n == 0 {
                        0
                    } else {
                        A.ca(n - 1) + 1
                    }
                }
            }
        }

        fn main() {}
    }

    // `crate::other::Stmt` has the same last segment as the module's `Stmt`, but it is another
    // type, so it must not be peeled as a cycle member (that gave a wall of 14 `TrRanked` errors).
    // The bound stays a premise on the original trait: with an `impl m::Tr for Vec<other::Stmt>`
    // the program runs (`tests/ranked_foreign_premise.rs`).
    #[subcrate(
        ::decycle,
        should_error = "the trait bound `Vec<other::Stmt>: m::Tr` is not satisfied",
        should_spanned = "Vec<crate::other::Stmt>: Tr",
        should_not_error = "other::Stmt: TrRanked"
    )]
    mod peel_foreign_last_segment {
        use decycle::decycle;

        pub mod other {
            pub struct Stmt;
        }

        #[decycle]
        mod m {
            #[decycle]
            pub trait Tr {
                fn f(&self) -> usize;
            }

            pub struct Stmt(pub Option<Box<Stmt>>);

            impl Tr for Stmt
            where
                Vec<crate::other::Stmt>: Tr,
            {
                fn f(&self) -> usize {
                    1
                }
            }
        }

        fn main() {}
    }

    // The `self::` twin of `peel_foreign_last_segment`. `validate_impl_where_bounds` used to
    // compare only the last path segment, so this bound passed and gave a wall of `TrRanked`
    // errors. A `self::` bound is always taken as cyclic, so this one clear error replaces the
    // wall.
    #[subcrate(
        ::decycle,
        should_error = "decycle: this cyclic bound's target is not a type the `unroll_traits` engine can rank-lower — its head is a container or non-cycle type (e.g. `Box<Stmt>`), so the ranked chain has no floor impl to descend through",
        should_error = "use `#[decycle(wrap_types)]` (it forwards a wrapped bound via a blanket `impl<T: Tr> Tr for Box<T>`), spell the trait bare to state the bound as a premise on the original trait, or bound a bare cycle type instead",
        should_error = "the trait bound `other::Stmt: Tr` is not satisfied",
        should_spanned = "crate::other::Stmt",
        should_not_error = "other::Stmt: TrRanked"
    )]
    mod self_qualified_foreign_last_segment {
        use decycle::decycle;

        pub mod other {
            pub struct Stmt;
        }

        #[decycle]
        mod m {
            #[decycle]
            pub trait Tr {
                fn f(&self) -> usize;
            }

            pub struct Stmt(pub Option<Box<Stmt>>);

            impl Tr for Stmt
            where
                crate::other::Stmt: self::Tr,
            {
                fn f(&self) -> usize {
                    1
                }
            }
        }

        fn main() {}
    }

    // Removing a wrapped cyclic bound is sound only if the container forwards the trait
    // (`impl<X: Tr> Tr for Box<X>`), and `Box` does not. The ranked engine peels such a bound
    // instead (`pass::ranked_wrapped_bound`).
    #[subcrate(
        ::decycle,
        should_error = "the trait bound `std::boxed::Box<__DecycleElem>: Tr` is not satisfied",
        should_error = "required by a bound in `stripped_wrapped_bound_needs_its_container_to_forward_the_trait`",
        should_spanned = "Box<Stmt>"
    )]
    mod wrapped_bound_not_forwarded {
        use decycle::decycle;

        #[decycle(wrap_types)]
        mod ast {
            #[decycle]
            pub trait Tr {
                fn f(&self) -> i64;
            }
            pub enum Stmt {
                Leaf(i64),
                Node(Box<Stmt>),
            }
            impl Tr for Stmt
            where
                Box<Stmt>: Tr,
            {
                fn f(&self) -> i64 {
                    match self {
                        Stmt::Leaf(n) => *n,
                        Stmt::Node(b) => b.f(),
                    }
                }
            }
        }

        fn main() {}
    }

    // The tuple's impl is outside the module, so it has no ranked impl, and the bare trait name in
    // a re-emitted body reaches only cycle members. Call it by the trait's path:
    // `<(B, Leaf) as crate::m::Loop>::step(..)` (`tests/wrapper_bridge.rs`).
    #[subcrate(
        ::decycle,
        should_error = "no method named `step` found for tuple `(B, Leaf)` in the current scope"
    )]
    mod wrapper_outside_method {
        pub mod other {
            pub struct Leaf;
            impl crate::m::Loop for Leaf {
                fn step(&self, _n: u32) -> u32 {
                    0
                }
            }
        }

        impl<X: m::Loop, Y: m::Loop> m::Loop for (X, Y) {
            fn step(&self, n: u32) -> u32 {
                self.0.step(n) + self.1.step(n)
            }
        }

        #[decycle::decycle]
        pub mod m {
            #[decycle]
            pub trait Loop {
                fn step(&self, n: u32) -> u32;
            }

            pub struct A;
            pub struct B;

            impl Loop for A
            where
                (B, crate::other::Leaf): Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        (B, crate::other::Leaf).step(n - 1) + 1
                    }
                }
            }

            impl Loop for B
            where
                A: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    A.step(n)
                }
            }
        }

        fn main() {}
    }

    // decycle cannot see through the alias `crate::aliases::L`, so the alias and the real path each
    // get a forwarding impl, and the two conflict. Write the type one way.
    #[subcrate(
        ::decycle,
        should_error = "conflicting implementations of trait `ranked_traits",
        should_error = "for type `Leaf`"
    )]
    mod wrapper_bridge_outside_alias {
        pub mod other {
            pub struct Leaf;
            impl crate::m::Loop for Leaf {
                fn step(&self, _n: u32) -> u32 {
                    100
                }
            }
        }

        pub mod aliases {
            pub type L = crate::other::Leaf;
        }

        #[decycle::decycle]
        pub mod m {
            #[decycle]
            pub trait Loop {
                fn step(&self, n: u32) -> u32;
            }

            pub struct A;
            pub struct B;

            impl<X: Loop, Y: Loop> Loop for (X, Y) {
                fn step(&self, n: u32) -> u32 {
                    self.0.step(n) + self.1.step(n)
                }
            }

            impl Loop for A
            where
                (B, crate::aliases::L): Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        (B, crate::other::Leaf).step(n - 1) + 1
                    }
                }
            }

            impl Loop for B
            where
                (A, crate::other::Leaf): Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        (A, crate::other::Leaf).step(n - 1) + 1
                    }
                }
            }
        }

        fn main() {
            use m::Loop;
            let _ = m::A.step(3);
        }
    }

    // A supertrait named by a path (`crate::m::Base`) opts out, so `self.base()` in a re-emitted
    // body has no rank to resolve at. The old trait solver reports E0283 and the next one E0275, so
    // the case checks only the obligation both name. `Base` or `self::Base` works
    // (`tests/decycle_supertraits.rs`).
    #[subcrate(
        ::decycle,
        should_error = "`m::Expr: ranked_traits",
        should_spanned = "base"
    )]
    mod decycle_supertrait_path {
        #[decycle::decycle]
        mod m {
            #[decycle]
            pub trait Base {
                fn base(&self) -> u32;
            }

            #[decycle]
            pub trait Eval: crate::m::Base {
                fn eval(&self) -> u32;
            }

            pub struct Expr(pub Option<Box<Term>>);
            pub struct Term(pub Option<Box<Expr>>);

            impl Base for Expr
            where
                Term: Base,
            {
                fn base(&self) -> u32 {
                    self.0.as_ref().map_or(1, |t| t.base())
                }
            }

            impl Base for Term
            where
                Expr: Base,
            {
                fn base(&self) -> u32 {
                    self.0.as_ref().map_or(1, |e| e.base())
                }
            }

            impl Eval for Expr
            where
                Term: Eval,
            {
                fn eval(&self) -> u32 {
                    self.base() + self.0.as_ref().map_or(0, |t| t.eval())
                }
            }

            impl Eval for Term
            where
                Expr: Eval,
            {
                fn eval(&self) -> u32 {
                    self.0.as_ref().map_or(0, |e| e.eval())
                }
            }
        }

        fn main() {}
    }

    // Nothing pins the rank of `self.base()`. The next trait solver used to pick the floor by
    // elimination, so this compiled and panicked at run time; the floor's decoy twin keeps the call
    // ambiguous on every solver. Fixes: a `Self: Base` bound, `trait Eval: Base`, or
    // `crate::m::Base::base(self)` (`tests/floor_by_elimination.rs`).
    #[subcrate(
        ::decycle,
        should_error = "type annotations needed",
        should_error = "multiple `impl`s satisfying `m::Expr: ranked_traits"
    )]
    mod ranked_floor_by_elimination {
        use decycle::decycle;

        #[decycle]
        mod m {
            #[decycle]
            pub trait Base {
                fn base(&self) -> u32;
            }
            #[decycle]
            pub trait Eval {
                fn eval(&self) -> u32;
            }
            pub struct Expr(pub Option<Box<Term>>);
            pub struct Term(pub Option<Box<Expr>>);
            impl Base for Expr
            where
                Term: Base,
            {
                fn base(&self) -> u32 {
                    self.0.as_ref().map_or(1, |t| t.base() + 1)
                }
            }
            impl Base for Term
            where
                Expr: Base,
            {
                fn base(&self) -> u32 {
                    self.0.as_ref().map_or(1, |e| e.base() + 1)
                }
            }
            impl Eval for Expr
            where
                Term: Base,
            {
                fn eval(&self) -> u32 {
                    self.base()
                }
            }
        }

        fn main() {
            use m::Eval;
            m::Expr(None).eval();
        }
    }

    // `Foreign` is a `use .. as` rename, which may be a cycle member under another name, so it gets
    // no forwarding ranked impl, and only the pair's floor is left. That used to be picked by
    // elimination: it compiled and panicked at run time. Name the part by its path or its own name
    // (`tests/wrapper_bridge.rs`).
    #[subcrate(
        ::decycle,
        should_error = "type annotations needed",
        should_error = "multiple `impl`s satisfying `(B, Leaf): ranked_traits"
    )]
    mod ranked_floor_by_elimination_tuple {
        use decycle::decycle;

        pub mod other {
            pub struct Leaf;
        }

        #[decycle]
        pub mod m {
            use crate::other::Leaf as Foreign;

            #[decycle]
            pub trait Loop {
                fn step(&self, n: u32) -> u32;
            }
            pub struct A;
            pub struct B;
            impl<X: Loop, Y: Loop> Loop for (X, Y) {
                fn step(&self, n: u32) -> u32 {
                    self.0.step(n) + self.1.step(n)
                }
            }
            impl Loop for A
            where
                (B, Foreign): Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        (B, Foreign).step(n - 1)
                    }
                }
            }
            impl Loop for B
            where
                A: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        A.step(n - 1) + 1
                    }
                }
            }
        }

        impl m::Loop for other::Leaf {
            fn step(&self, _n: u32) -> u32 {
                100
            }
        }

        fn main() {
            use m::Loop;
            m::A.step(5);
        }
    }

    // A limit: a bound on a projection that names no type of the module (`<Alias as Proj>::Y`, with
    // `Y = B`) is no cycle edge to either engine, so rustc overflows. This is the module that
    // `process_module_with_graph` hands the engine when a custom `peel` gives `B` for the
    // projection, so the graph cannot help here. A projection whose own type names `B`
    // (`<Wrap<B> as Proj>::Y`) works (`tests/graph_entry.rs`).
    #[subcrate(
        ::decycle,
        should_error = "overflow evaluating the requirement `B: m::Loop`"
    )]
    mod projection_naming_no_member {
        use decycle::decycle;

        pub struct Alias;

        pub trait Proj {
            type Y;
        }

        #[decycle]
        pub mod m {
            #[decycle]
            pub trait Loop {
                fn step(&self, n: u32) -> u32;
            }
            pub struct A;
            pub struct B;
            impl crate::Proj for crate::Alias {
                type Y = B;
            }
            impl Loop for A
            where
                <crate::Alias as crate::Proj>::Y: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        B.step(n - 1)
                    }
                }
            }
            impl Loop for B
            where
                A: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    A.step(n) + 1
                }
            }
        }

        fn main() {
            use m::Loop;
            m::A.step(5);
        }
    }

    #[subcrate(
        ::decycle,
        should_error = "overflow evaluating the requirement `A: m::Loop`",
        should_error = "overflow evaluating the requirement `B: m::Loop`"
    )]
    mod projection_naming_no_member_structural {
        use decycle::decycle;

        pub struct Alias;

        pub trait Proj {
            type Y;
        }

        #[decycle(wrap_types)]
        pub mod m {
            #[decycle]
            pub trait Loop {
                fn step(&self, n: u32) -> u32;
            }
            pub struct A;
            pub struct B;
            impl crate::Proj for crate::Alias {
                type Y = B;
            }
            impl Loop for A
            where
                <crate::Alias as crate::Proj>::Y: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        B.step(n - 1)
                    }
                }
            }
            impl Loop for B
            where
                A: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    A.step(n) + 1
                }
            }
        }

        fn main() {
            use m::Loop;
            m::A.step(5);
        }
    }
}

/// Cycles that grow, in a bound or in an instantiation.
mod growth {
    use subcrate::subcrate;

    // Before the cap, the walk ran inside the macro until rustc crashed (SIGSEGV). The body never
    // makes the growing call: the walk looks only at the bound, and a recursing body would add
    // rustc's own E0275.
    #[subcrate(
        ::decycle,
        should_error = "decycle: the cyclic where-bounds reachable from this impl never close — after 1000 distinct obligations the walk is still growing (currently proving `__DecycleNat_A_m < Vec < Vec < Vec < Vec < Vec < Vec < Vec <…: Tr<…>`); a bound's type argument grows along a cycle edge (a non-regular bound such as `A<Vec<X>>: Tr` on `impl<X> Tr for A<X>`), which no engine can break — rustc itself cannot monomorphize it",
        should_error = "make every cycle edge re-state the same instantiation (only the impl's own type parameters, unchanged, in the bound's arguments), or erase the growing argument behind one fixed type (e.g. a `&mut dyn …` stream) at the recursion boundary",
        should_spanned = "A<X>"
    )]
    mod growing_cyclic_bound {
        use decycle::decycle;

        #[decycle]
        mod m {
            use std::marker::PhantomData;

            #[decycle]
            pub trait Tr<X> {
                fn go(&self, n: usize) -> usize;
            }

            pub struct A<X>(pub PhantomData<X>);

            impl<X> Tr<X> for A<X>
            where
                A<Vec<X>>: Tr<Vec<X>>,
            {
                fn go(&self, n: usize) -> usize {
                    n
                }
            }
        }

        fn main() {}
    }

    // Without this check it compiled up to codegen, and then gave an E0275 on the innocent blanket
    // impl for `&mut T`, with no word about decycle or the fix. See `decycle-impl/src/growth.rs`.
    #[subcrate(
        ::decycle,
        should_error = "decycle: this recursive call reborrows `eval`'s own by-value generic parameter, so each level instantiates it one `&mut` deeper (`eval::<S>` → `eval::<&mut S>` → `eval::<&mut &mut S>` → …). The obligation cycle is breakable; this instantiation cycle is not — the growth is in the monomorphisation, and no engine can close it (rustc reports it as \"reached the recursion limit while instantiating\", or as an E0275 against whatever blanket impl `&mut _` needs).",
        should_error = "overflow evaluating the requirement `A: Eval`",
        should_error = "overflow evaluating the requirement `B: Eval`"
    )]
    mod value_generic_growth_ranked {
        use decycle::decycle;

        pub trait Src {
            fn tick(&mut self) -> u32;
        }
        impl Src for u32 {
            fn tick(&mut self) -> u32 {
                *self
            }
        }
        impl<T: Src + ?Sized> Src for &mut T {
            fn tick(&mut self) -> u32 {
                (**self).tick()
            }
        }

        #[decycle]
        mod m {
            use super::Src;

            #[decycle]
            pub trait Eval {
                fn eval<S: Src>(src: S, depth: u32) -> u32;
            }

            pub struct A;
            pub struct B;

            impl Eval for A
            where
                B: Eval,
            {
                fn eval<S: Src>(mut src: S, depth: u32) -> u32 {
                    if depth == 0 {
                        return src.tick();
                    }
                    <B as Eval>::eval(&mut src, depth - 1)
                }
            }

            impl Eval for B
            where
                A: Eval,
            {
                fn eval<S: Src>(mut src: S, depth: u32) -> u32 {
                    if depth == 0 {
                        return src.tick();
                    }
                    <A as Eval>::eval(&mut src, depth - 1)
                }
            }
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        should_error = "decycle: this recursive call reborrows `eval`'s own by-value generic parameter, so each level instantiates it one `&mut` deeper (`eval::<S>` → `eval::<&mut S>` → `eval::<&mut &mut S>` → …). The obligation cycle is breakable; this instantiation cycle is not — the growth is in the monomorphisation, and no engine can close it (rustc reports it as \"reached the recursion limit while instantiating\", or as an E0275 against whatever blanket impl `&mut _` needs).",
        should_error = "cannot find attribute `decycle` in this scope",
        should_error = "overflow evaluating the requirement `A: Eval`",
        should_error = "overflow evaluating the requirement `B: Eval`",
        should_spanned = "&mut src"
    )]
    mod value_generic_growth_structural {
        use decycle::decycle;

        pub trait Src {
            fn tick(&mut self) -> u32;
        }
        impl Src for u32 {
            fn tick(&mut self) -> u32 {
                *self
            }
        }
        impl<T: Src + ?Sized> Src for &mut T {
            fn tick(&mut self) -> u32 {
                (**self).tick()
            }
        }

        #[decycle(wrap_types)]
        mod m {
            use super::Src;

            #[decycle]
            pub trait Eval {
                fn eval<S: Src>(src: S, depth: u32) -> u32;
            }

            pub struct A;
            pub struct B;

            impl Eval for A
            where
                B: Eval,
            {
                fn eval<S: Src>(mut src: S, depth: u32) -> u32 {
                    if depth == 0 {
                        return src.tick();
                    }
                    <B as Eval>::eval(&mut src, depth - 1)
                }
            }

            impl Eval for B
            where
                A: Eval,
            {
                fn eval<S: Src>(mut src: S, depth: u32) -> u32 {
                    if depth == 0 {
                        return src.tick();
                    }
                    <A as Eval>::eval(&mut src, depth - 1)
                }
            }
        }

        fn main() {}
    }

    // The shape found in the wild: syan's `#[derive(Parse)]` output before its commit `1e7255c`.
    // The generic is an `impl Trait` argument, and the reborrowed binding is a local made from it,
    // which is why `growth.rs` follows taint through `let`. A call like `erase(&mut s)` is
    // correctly not flagged: it does close the set of instantiations.
    #[subcrate(
        ::decycle,
        should_error = "decycle: this recursive call reborrows `parse`'s own by-value generic parameter, so each level instantiates it one `&mut` deeper (`parse::<S>` → `parse::<&mut S>` → `parse::<&mut &mut S>` → …). The obligation cycle is breakable; this instantiation cycle is not — the growth is in the monomorphisation, and no engine can close it (rustc reports it as \"reached the recursion limit while instantiating\", or as an E0275 against whatever blanket impl `&mut _` needs).",
        should_error = "overflow evaluating the requirement `m::Expr: m::Parse`",
        should_error = "overflow evaluating the requirement `m::Stmt: m::Parse`"
    )]
    mod value_generic_growth_apit {
        use decycle::decycle;

        pub trait Src {
            type Out: Src;
            fn into_src(self) -> Self::Out;
            fn tick(&mut self) -> u32;
        }
        impl Src for u32 {
            type Out = u32;
            fn into_src(self) -> u32 {
                self
            }
            fn tick(&mut self) -> u32 {
                *self
            }
        }
        impl<T: Src + ?Sized> Src for &mut T {
            type Out = Self;
            fn into_src(self) -> Self {
                self
            }
            fn tick(&mut self) -> u32 {
                (**self).tick()
            }
        }

        #[decycle]
        mod m {
            use super::Src;

            #[decycle]
            pub trait Parse {
                fn parse(src: impl Src, depth: u32) -> u32;
            }

            pub struct Expr;
            pub struct Stmt;

            impl Parse for Expr
            where
                Stmt: Parse,
            {
                fn parse(src: impl Src, depth: u32) -> u32 {
                    let mut s = src.into_src();
                    if depth == 0 {
                        return s.tick();
                    }
                    <Stmt as Parse>::parse(&mut s, depth - 1)
                }
            }

            impl Parse for Stmt
            where
                Expr: Parse,
            {
                fn parse(src: impl Src, depth: u32) -> u32 {
                    let mut s = src.into_src();
                    if depth == 0 {
                        return s.tick();
                    }
                    <Expr as Parse>::parse(&mut s, depth - 1)
                }
            }
        }

        fn main() {}
    }

    // In this UFCS call the receiver is `args[0]`, but the scan used to start at 1, so it checked
    // `&B` in place of the by-value argument, and the growth was missed.
    #[subcrate(
        ::decycle,
        should_error = "decycle: this recursive call reborrows `eval`'s own by-value generic parameter, so each level instantiates it one `&mut` deeper (`eval::<S>` → `eval::<&mut S>` → `eval::<&mut &mut S>` → …). The obligation cycle is breakable; this instantiation cycle is not — the growth is in the monomorphisation, and no engine can close it (rustc reports it as \"reached the recursion limit while instantiating\", or as an E0275 against whatever blanket impl `&mut _` needs).",
        should_error = "overflow evaluating the requirement `A: Eval`",
        should_error = "overflow evaluating the requirement `B: Eval`"
    )]
    mod value_generic_growth_ufcs_receiver {
        use decycle::decycle;

        pub trait Src {
            fn tick(&mut self) -> u32;
        }
        impl Src for u32 {
            fn tick(&mut self) -> u32 {
                *self
            }
        }
        impl<T: Src + ?Sized> Src for &mut T {
            fn tick(&mut self) -> u32 {
                (**self).tick()
            }
        }

        #[decycle]
        mod m {
            use super::Src;

            #[decycle]
            pub trait Eval {
                fn eval<S: Src>(&self, src: S, depth: u32) -> u32;
            }

            pub struct A;
            pub struct B;

            impl Eval for A
            where
                B: Eval,
            {
                fn eval<S: Src>(&self, mut src: S, depth: u32) -> u32 {
                    if depth == 0 {
                        return src.tick();
                    }
                    <B as Eval>::eval(&B, &mut src, depth - 1)
                }
            }

            impl Eval for B
            where
                A: Eval,
            {
                fn eval<S: Src>(&self, mut src: S, depth: u32) -> u32 {
                    if depth == 0 {
                        return src.tick();
                    }
                    <A as Eval>::eval(&A, &mut src, depth - 1)
                }
            }
        }

        fn main() {}
    }

    // The growth pre-pass runs first and no longer checks the markers. It used to report the
    // marker's "takes no arguments" error instead, and the growth not at all.
    #[subcrate(
        ::decycle,
        should_error = "decycle: this recursive call reborrows `eval`'s own by-value generic parameter, so each level instantiates it one `&mut` deeper (`eval::<S>` → `eval::<&mut S>` → `eval::<&mut &mut S>` → …). The obligation cycle is breakable; this instantiation cycle is not — the growth is in the monomorphisation, and no engine can close it (rustc reports it as \"reached the recursion limit while instantiating\", or as an E0275 against whatever blanket impl `&mut _` needs).",
        should_error = "cannot find attribute `decycle` in this scope",
        should_error = "overflow evaluating the requirement `A: Eval`",
        should_error = "overflow evaluating the requirement `B: Eval`",
        should_spanned = "&mut src"
    )]
    mod value_generic_growth_before_marker_args_structural {
        use decycle::decycle;

        pub trait Src {
            fn tick(&mut self) -> u32;
        }
        impl Src for u32 {
            fn tick(&mut self) -> u32 {
                *self
            }
        }
        impl<T: Src + ?Sized> Src for &mut T {
            fn tick(&mut self) -> u32 {
                (**self).tick()
            }
        }

        #[decycle(wrap_types)]
        mod m {
            use super::Src;

            #[decycle(recurse_level = 3)]
            pub trait Eval {
                fn eval<S: Src>(src: S, depth: u32) -> u32;
            }

            pub struct A;
            pub struct B;

            impl Eval for A
            where
                B: Eval,
            {
                fn eval<S: Src>(mut src: S, depth: u32) -> u32 {
                    if depth == 0 {
                        return src.tick();
                    }
                    <B as Eval>::eval(&mut src, depth - 1)
                }
            }

            impl Eval for B
            where
                A: Eval,
            {
                fn eval<S: Src>(mut src: S, depth: u32) -> u32 {
                    if depth == 0 {
                        return src.tick();
                    }
                    <A as Eval>::eval(&mut src, depth - 1)
                }
            }
        }

        fn main() {}
    }
}

/// The flatten-bounds engine, `#[decycle(flatten_bounds)]`: its arguments, rules and announced
/// types.
mod flatten_bounds {
    use subcrate::subcrate;

    #[subcrate(
        ::decycle,
        should_error = "`flatten_bounds` and `wrap_types` are two engines: pick one",
        error_count = 1
    )]
    mod with_wrap_types {
        #[decycle::decycle(flatten_bounds, wrap_types)]
        mod m {
            #[decycle]
            pub trait Tr {
                fn f(&self);
            }
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        should_error = "`flatten_bounds` and `unroll_traits` are two engines: pick one",
        error_count = 1
    )]
    mod with_unroll_traits {
        #[decycle::decycle(flatten_bounds, unroll_traits)]
        mod m {
            #[decycle]
            pub trait Tr {
                fn f(&self);
            }
        }

        fn main() {}
    }

    // The old name of `wrap_types` is the same engine.
    #[subcrate(
        ::decycle,
        should_error = "`flatten_bounds` and `wrap_types` are two engines: pick one",
        error_count = 1
    )]
    mod with_structural {
        #[decycle::decycle(flatten_bounds, structural)]
        mod m {
            #[decycle]
            pub trait Tr {
                fn f(&self);
            }
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        should_error = "recurse_level / support_infinite_cycle are not supported with `flatten_bounds`",
        error_count = 1
    )]
    mod with_recurse_level {
        #[decycle::decycle(flatten_bounds, recurse_level = 3)]
        mod m {
            #[decycle]
            pub trait Tr {
                fn f(&self);
            }
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        error_count = 1,
        should_error = "`flatten_bounds` applies to a `#[decycle]` module, not a trait",
        should_error = "write it on the enclosing `#[decycle] mod`",
        should_spanned = "#[decycle::decycle(flatten_bounds)]"
    )]
    mod on_a_trait {
        #[decycle::decycle(flatten_bounds)]
        pub trait T {
            fn f(&self) -> usize;
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        error_count = 1,
        should_error = "cannot detect traits nor `use` statement annotated with #[decycle]",
        should_spanned = "#[decycle::decycle(flatten_bounds)]"
    )]
    mod no_decycle_trait {
        #[decycle::decycle(flatten_bounds)]
        mod m {
            pub trait Ev {
                fn ev(&self) -> i64;
            }
        }

        fn main() {}
    }

    // The engine reads each trait of a `#[decycle] use` from its announcement, for its rules, and
    // `#[decycle] use` fetches it through the macro that announces it. This trait is not
    // announced, so there is no such macro. The `wrap_types` engine takes the same module
    // (`tests/annotations.rs`).
    #[subcrate(
        ::decycle,
        should_error = "cannot find macro `Size` in this scope",
        error_count = 1
    )]
    mod flatten_bounds_needs_an_announced_trait {
        pub trait Size {
            fn size(&self) -> usize;
        }

        #[decycle::decycle(flatten_bounds)]
        mod m {
            #[decycle]
            use crate::Size;

            pub struct A(pub Option<Box<B>>);
            pub struct B(pub Option<Box<A>>);

            impl Size for A
            where
                B: Size,
            {
                fn size(&self) -> usize {
                    self.0.as_ref().map_or(0, |b| b.size()) + 1
                }
            }

            impl Size for B
            where
                A: Size,
            {
                fn size(&self) -> usize {
                    self.0.as_ref().map_or(0, |a| a.size()) + 1
                }
            }
        }

        fn main() {}
    }

    // Without a rule for `Vec`, `Vec<S>: Count` is a leaf: it stays as written, and decycle does
    // not peel it to `S: Count`. rustc then proves it with the impl for `Vec<T>`, which leads back
    // to `S: Count`: the cycle is not broken.
    #[subcrate(
        ::decycle,
        error_count = 1,
        should_error = "overflow evaluating the requirement"
    )]
    mod unmatched_bound_on_a_cycle {
        #[decycle::decycle]
        pub trait Count {
            fn count(&self) -> usize;
        }

        impl<T: Count> Count for Vec<T> {
            fn count(&self) -> usize {
                self.iter().map(Count::count).sum()
            }
        }

        #[decycle::decycle(flatten_bounds)]
        mod m {
            #[decycle]
            use super::Count;

            pub struct S(pub Vec<S>);

            impl Count for S
            where
                Vec<S>: Count,
            {
                fn count(&self) -> usize {
                    1 + self.0.count()
                }
            }
        }

        fn main() {
            let _ = Count::count(&m::S(Vec::new()));
        }
    }

    // `A<str>: Marker` needs `B<str>: Marker`, whose impl needs `str: Sized`, as without decycle.
    #[subcrate(
        ::decycle,
        error_count = 1,
        should_error = "the size for values of type `str` cannot be known at compilation time"
    )]
    mod implicit_sized_on_a_cycle {
        #[decycle::decycle(flatten_bounds)]
        pub mod m {
            #[decycle]
            pub trait Marker {
                fn mark() -> &'static str;
            }

            pub struct A<T: ?Sized>(pub Box<T>);
            pub struct B<T: ?Sized>(pub Box<T>);

            impl<T: ?Sized> Marker for A<T>
            where
                B<T>: Marker,
            {
                fn mark() -> &'static str {
                    "A"
                }
            }

            impl<T> Marker for B<T>
            where
                A<T>: Marker,
            {
                fn mark() -> &'static str {
                    "B"
                }
            }
        }

        fn mark<X: m::Marker + ?Sized>() -> &'static str {
            X::mark()
        }

        fn main() {
            let _ = mark::<m::A<str>>();
        }
    }

    #[subcrate(
        ::decycle,
        error_count = 1,
        should_error = "decycle: `G<W<W<W<W<W<W<W<W<T>>>>>>>>>: Count` grows without end through the impls",
        should_error = "a bound that comes back on a bigger type each time never closes a cycle; bound the type itself"
    )]
    mod growing_type {
        #[decycle::decycle(flatten_bounds)]
        mod m {
            #[decycle]
            pub trait Count {
                fn count(&self) -> usize;
            }

            pub struct G<T>(pub T);
            pub struct W<T>(pub T);

            // G<T> -> G<W<T>> -> G<W<W<T>>> -> ...
            impl<T> Count for G<T>
            where
                G<W<T>>: Count,
            {
                fn count(&self) -> usize {
                    0
                }
            }
        }

        fn main() {}
    }

    // `Wrap<Stmt<S>>: Tr` needs `<Stmt<S> as Tr>::Out: Clone`, which cannot be written in the
    // impl of `Stmt` (`Stmt<S>::Out` is ambiguous). Replaced without it, the bound would hold for
    // every `S`, and `(&w).name()` would call `Fallback::name`: a program that compiles and does
    // something else. Before, it did.
    #[subcrate(
        ::decycle,
        error_count = 1,
        should_error = "decycle: this bound is on a cycle through `Wrap<Stmt<S>>: Tr`, and what proves that needs `T::Out: Clone`, a bound on an associated type of a parameter, which cannot be written once the parameter is a concrete type: the bounds on the cycle cannot be replaced without it",
        should_error = "name the trait of the associated type (`<T as Trait>::Out`): such a bound is carried as written, if the trait is not on the cycle"
    )]
    mod bound_on_an_associated_type_through_a_cycle {
        #[decycle::decycle(flatten_bounds)]
        pub mod m {
            use std::marker::PhantomData;

            #[decycle]
            pub trait Tr {
                type Out;
                fn name(&self) -> String;
            }
            pub trait Fallback {
                fn name(&self) -> String;
            }
            impl<T> Fallback for &T {
                fn name(&self) -> String {
                    "fallback".to_string()
                }
            }

            pub struct Wrap<T>(pub T);
            impl<T: Tr> Tr for Wrap<T>
            where
                T::Out: Clone,
            {
                type Out = ();
                fn name(&self) -> String {
                    "Tr for Wrap".to_string()
                }
            }

            pub struct Stmt<S>(pub PhantomData<S>);
            impl<S> Tr for Stmt<S>
            where
                Wrap<Stmt<S>>: Tr,
            {
                type Out = S;
                fn name(&self) -> String {
                    #[allow(unused_imports)]
                    use Fallback as _;
                    let w: Wrap<Stmt<S>> = Wrap(Stmt(PhantomData));
                    (&w).name()
                }
            }
        }

        fn main() {}
    }

    // `<Stmt<S> as Tr<A>>::Error` is read by proving `Stmt<S>: Tr<A>`, which is on a cycle with
    // `Expr`'s impl: rustc would overflow (`E0275`), as it did before.
    #[subcrate(
        ::decycle,
        error_count = 1,
        should_error = "decycle: this bound names `<Stmt<S> as Tr<A>>::Error`, an associated type of `Stmt<S>: Tr<A>`, which is on a cycle with this impl",
        should_error = "rustc must prove `Stmt<S>: Tr<A>` to read the type, which needs this impl again (`E0275`); once the cycle is broken, rustc reads the type from the impl that proves it, so leave the bound out, or bound the type that impl gives it"
    )]
    mod bound_on_an_associated_type_of_a_type_on_the_cycle {
        #[decycle::decycle(flatten_bounds)]
        pub mod m {
            #[decycle]
            pub trait Tr<A> {
                type Error;
                fn run(&self, a: &A) -> Result<usize, Self::Error>;
            }
            pub struct Expr<S>(pub Option<Box<Stmt<S>>>);
            pub struct Stmt<S>(pub Option<Box<Expr<S>>>, pub S);

            impl<S, A> Tr<A> for Expr<S>
            where
                Stmt<S>: Tr<A>,
                <Stmt<S> as Tr<A>>::Error: Into<String>,
            {
                type Error = String;
                fn run(&self, a: &A) -> Result<usize, String> {
                    match &self.0 {
                        Some(s) => s.run(a).map_err(Into::into),
                        None => Ok(1),
                    }
                }
            }
            impl<S, A> Tr<A> for Stmt<S>
            where
                Expr<S>: Tr<A>,
            {
                type Error = String;
                fn run(&self, a: &A) -> Result<usize, String> {
                    match &self.0 {
                        Some(e) => e.run(a).map(|n| n + 1),
                        None => Ok(1),
                    }
                }
            }
        }

        fn main() {}
    }

    // A bound with an associated-type constraint is followed as its trait bound. On a cycle, the
    // constraint would be lost. Before, the cycle was not seen, and rustc overflowed (`E0275`).
    #[subcrate(
        ::decycle,
        error_count = 1,
        should_error = "decycle: this bound is on a cycle through `Stmt<S>: Tr<A, Error = String>`, whose associated-type constraint would be lost when the bounds on the cycle are replaced",
        should_error = "write the bound without the constraint: once it is replaced, rustc reads the associated type from the impl that proves it"
    )]
    mod constraint_on_a_cycle {
        #[decycle::decycle(flatten_bounds)]
        pub mod m {
            #[decycle]
            pub trait Tr<A> {
                type Error;
                fn run(&self, a: &A) -> Result<usize, Self::Error>;
            }
            pub struct Expr<S>(pub Option<Box<Stmt<S>>>);
            pub struct Stmt<S>(pub Option<Box<Expr<S>>>, pub S);

            impl<S, A> Tr<A> for Expr<S>
            where
                Stmt<S>: Tr<A, Error = String>,
            {
                type Error = String;
                fn run(&self, a: &A) -> Result<usize, String> {
                    match &self.0 {
                        Some(s) => s.run(a),
                        None => Ok(1),
                    }
                }
            }
            impl<S, A> Tr<A> for Stmt<S>
            where
                Expr<S>: Tr<A>,
            {
                type Error = String;
                fn run(&self, a: &A) -> Result<usize, String> {
                    match &self.0 {
                        Some(e) => e.run(a).map(|n| n + 1),
                        None => Ok(1),
                    }
                }
            }
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        error_count = 1,
        should_error = "decycle: repetitions are not supported in a rule",
        should_error = "write one rule for each shape, as `($a:ty, $b:ty)` and `($a:ty, $b:ty, $c:ty)`"
    )]
    mod rule_repetition {
        #[decycle::decycle(flatten_bounds)]
        mod m {
            #[decycle]
            #[decycle::announce::announce(
                announce = ::decycle::announce,
                meta = decycle::rules(($($t:ty),*) => { $($t: Count),* })
            )]
            pub trait Count {
                fn count(&self) -> usize;
            }
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        error_count = 1,
        should_error = "decycle: `:ident` is not supported in the pattern of a rule",
        should_error = "use `$x:ty` for a type, `$x:lifetime` for a lifetime, or `$x:expr` for a const value",
        should_spanned = "ident"
    )]
    mod rule_fragment {
        #[decycle::decycle(flatten_bounds)]
        mod m {
            #[decycle]
            #[decycle::announce::announce(
                announce = ::decycle::announce,
                meta = decycle::rules((Vec<$t:ident>) => { $t: Count })
            )]
            pub trait Count {
                fn count(&self) -> usize;
            }
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        error_count = 1,
        should_error = "decycle: `$u` is not bound by the pattern of the rule",
        should_spanned = "u"
    )]
    mod rule_unbound_metavariable {
        #[decycle::decycle(flatten_bounds)]
        mod m {
            #[decycle]
            #[decycle::announce::announce(
                announce = ::decycle::announce,
                meta = decycle::rules((Vec<$t:ty>) => { $u: Count })
            )]
            pub trait Count {
                fn count(&self) -> usize;
            }
        }

        fn main() {}
    }

    // A rule is read in the impls of other types, where `Self` is that impl's own type.
    #[subcrate(
        ::decycle,
        error_count = 1,
        should_error = "decycle: a rule cannot name `Self`",
        should_error = "name the type by the pattern and its metavariables, as `Wrapper<$t>: Marker` for the pattern `Wrapper<$t:ty>`",
        should_spanned = "Self"
    )]
    mod rule_names_self {
        pub trait Marker {}

        pub struct Wrapper<T>(pub Option<Box<T>>);

        #[decycle::announce::announce(
            announce = ::decycle::announce,
            meta = decycle::rules((Wrapper<$t:ty>) => { $t: crate::Size, Self: crate::Marker })
        )]
        pub trait Size {
            fn size(&self) -> usize;
        }

        #[decycle::decycle(flatten_bounds)]
        mod m {
            #[decycle]
            use super::Size;

            pub struct Tree(pub super::Wrapper<Tree>);

            impl Size for Tree
            where
                Wrapper<Tree>: Size,
            {
                fn size(&self) -> usize {
                    0
                }
            }
            use super::Wrapper;
        }

        fn main() {}
    }

    // `Helper` in the rule means `defs::Helper`. In `m` it would mean `m::Helper`.
    #[subcrate(
        ::decycle,
        error_count = 1,
        should_error = "decycle: `Helper`, in the rules of `Size`, is a relative path, which resolves only where the trait is defined: this module cannot follow it",
        should_error = "write it by its absolute path in the rule (`crate::defs::Helper`, `::core::fmt::Debug`)",
        should_spanned = "Size"
    )]
    mod rule_relative_name {
        pub mod defs {
            pub trait Helper {}

            #[decycle::announce::announce(
                announce = ::decycle::announce,
                allow_std_prelude = true,
                meta = decycle::rules((Vec<$t:ty>) => { $t: Size + Helper })
            )]
            pub trait Size {
                fn size(&self) -> usize;
            }
        }

        #[decycle::decycle(flatten_bounds)]
        mod m {
            #[decycle]
            use super::defs::Size;

            pub trait Helper {}

            pub struct Tree(pub Vec<Tree>);
            impl Helper for Tree {}

            impl Size for Tree
            where
                Vec<Tree>: Size,
            {
                fn size(&self) -> usize {
                    0
                }
            }
        }

        fn main() {}
    }

    // A type announced outside a `#[decycle(flatten_bounds)]` module carries no impls.
    #[subcrate(
        ::decycle,
        error_count = 1,
        should_error = "decycle: `Plain` is announced without its impls",
        should_error = "announce the type in a `#[decycle(flatten_bounds)]` module, which adds its impls to the announcement; or give the traits rules for it with `decycle::rules(..)` and drop it from `#[decycle] use`",
        should_spanned = "Plain"
    )]
    mod type_without_impls {
        #[decycle::decycle]
        pub trait Count {
            fn count(&self) -> usize;
        }

        #[decycle::announce::announce(announce = ::decycle::announce)]
        pub struct Plain<T>(pub T);

        #[decycle::decycle(flatten_bounds)]
        mod m {
            #[decycle]
            use super::{Count, Plain};

            pub struct S;

            impl Count for S
            where
                Plain<S>: Count,
            {
                fn count(&self) -> usize {
                    0
                }
            }
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        error_count = 1,
        should_error = "decycle: `#[decycle] use` in a `#[decycle(flatten_bounds)]` module brings in a trait, or a struct, enum or union announced by such a module, and `Alias` is neither",
        should_spanned = "Alias"
    )]
    mod use_not_a_trait_or_type {
        #[decycle::announce::announce(announce = ::decycle::announce)]
        pub type Alias = u8;

        #[decycle::decycle(flatten_bounds)]
        mod m {
            #[decycle]
            use super::Alias;

            #[decycle]
            pub trait Tr {
                fn f(&self);
            }
        }

        fn main() {}
    }

    // `Helper` is relative to `data`, which has no `module = path`: its announced impls name it as
    // `Helper`, which does not resolve in `user`.
    #[subcrate(
        ::decycle,
        error_count = 1,
        should_error = "decycle: `Helper`, in the impls announced with `Data`, is a relative path, which resolves only in the module that announces them: this module cannot follow it",
        should_error = "write it by its absolute path in the impls (`::core::fmt::Debug`, `crate::m::Helper`), or give the `#[decycle(flatten_bounds)]` module that announces them `module = crate::path::to::module`, which writes its own types and traits by their absolute paths",
        should_spanned = "Data"
    )]
    mod relative_announced_path {
        #[decycle::decycle]
        pub trait Count {
            fn count(&self) -> usize;
        }

        #[decycle::decycle(flatten_bounds)]
        pub mod data {
            #[decycle]
            use super::Count;

            pub struct Helper<T>(pub T);

            // The field is absolute, as announce requires; the bound of the impl is not.
            #[decycle::announce::announce(announce = ::decycle::announce)]
            pub struct Data<T>(pub crate::data::Helper<T>);

            impl<T> Count for Data<T>
            where
                Helper<T>: Count,
            {
                fn count(&self) -> usize {
                    self.0.count()
                }
            }

            impl<T: Count> Count for Helper<T> {
                fn count(&self) -> usize {
                    self.0.count()
                }
            }
        }

        #[decycle::decycle(flatten_bounds)]
        mod user {
            #[decycle]
            use super::data::Data;
            #[decycle]
            use super::Count;

            pub struct S;

            impl Count for S
            where
                Data<S>: Count,
            {
                fn count(&self) -> usize {
                    0
                }
            }
        }

        fn main() {}
    }

    // The arguments of the trait of an announced impl are compared with the bound's by their
    // names: `Helper` there is `data::Helper`, and `user` has another one.
    #[subcrate(
        ::decycle,
        error_count = 1,
        should_error = "decycle: `Helper`, in the impls announced with `Data`, is a relative path, which resolves only in the module that announces them: this module cannot follow it",
        should_spanned = "Data"
    )]
    mod relative_announced_trait_argument {
        #[decycle::decycle]
        pub trait Tagged<X> {
            fn tagged(&self) -> usize;
        }

        #[decycle::decycle(flatten_bounds)]
        pub mod data {
            #[decycle]
            use super::Tagged;

            pub struct Helper;

            #[decycle::announce::announce(announce = ::decycle::announce)]
            pub struct Data<T>(pub ::core::option::Option<::std::boxed::Box<T>>);

            impl<T> Tagged<Helper> for Data<T>
            where
                T: Tagged<u8>,
            {
                fn tagged(&self) -> usize {
                    1
                }
            }
        }

        #[decycle::decycle(flatten_bounds)]
        mod user {
            #[decycle]
            use super::data::Data;
            #[decycle]
            use super::Tagged;

            pub struct Helper;

            pub struct Node(pub Data<Node>);

            impl Tagged<u8> for Node
            where
                Data<Node>: Tagged<Helper>,
            {
                fn tagged(&self) -> usize {
                    2
                }
            }
        }

        fn main() {}
    }

    // A trait that the announcing module imports is relative too: a bound on it may reach the
    // `where` clauses of the module reading the impls, where `Debug` names nothing.
    #[subcrate(
        ::decycle,
        error_count = 1,
        should_error = "decycle: `Debug`, in the impls announced with `Tree`, is a relative path, which resolves only in the module that announces them: this module cannot follow it",
        should_spanned = "Tree"
    )]
    mod relative_announced_trait {
        #[decycle::decycle]
        pub trait Size {
            fn size(&self) -> usize;
        }

        #[decycle::decycle(flatten_bounds, module = crate::trees)]
        pub mod trees {
            #[decycle]
            use super::Size;
            use std::fmt::Debug;

            #[decycle::announce::announce(announce = ::decycle::announce)]
            pub struct Tree<T>(pub ::std::vec::Vec<T>);

            impl<T: Debug> Size for Tree<T> {
                fn size(&self) -> usize {
                    self.0.len()
                }
            }
        }

        #[decycle::decycle(flatten_bounds)]
        mod user {
            #[decycle]
            use super::trees::Tree;
            #[decycle]
            use super::Size;

            #[derive(Debug)]
            pub struct S;

            impl Size for S
            where
                Tree<S>: Size,
            {
                fn size(&self) -> usize {
                    0
                }
            }
        }

        fn main() {}
    }
}

/// The engine keywords, `unroll_traits` and `wrap_types`, and the old names that still work with a
/// deprecation warning: the keyword `structural`, and the API paths `decycle::ranked` and
/// `decycle::structural`. Each case denies `deprecated`, so that the warning is an error here.
mod engine_names {
    use subcrate::subcrate;

    #[subcrate(
        ::decycle,
        should_error = "`unroll_traits` and `wrap_types` are two engines: pick one",
        should_spanned = "#[decycle::decycle(unroll_traits, wrap_types)]",
        error_count = 1
    )]
    mod two_engines {
        #[decycle::decycle(unroll_traits, wrap_types)]
        mod m {
            #[decycle]
            pub trait Tr {
                fn f(&self) -> u32;
            }
            pub struct A;
            impl Tr for A {
                fn f(&self) -> u32 {
                    0
                }
            }
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        should_error = "recurse_level / support_infinite_cycle are not supported with `wrap_types`",
        should_spanned = "#[decycle::decycle(wrap_types, recurse_level = 3)]",
        error_count = 1
    )]
    mod wrap_types_with_recurse_level {
        #[decycle::decycle(wrap_types, recurse_level = 3)]
        mod m {
            #[decycle]
            pub trait Tr {
                fn f(&self) -> u32;
            }
            pub struct A;
            impl Tr for A {
                fn f(&self) -> u32 {
                    0
                }
            }
        }

        fn main() {}
    }

    // The old name and the new one are the same argument.
    #[subcrate(
        ::decycle,
        should_error = "duplicate argument 'wrap_types'",
        should_spanned = "wrap_types",
        error_count = 1
    )]
    mod old_and_new_name {
        #[decycle::decycle(structural, wrap_types)]
        mod m {
            #[decycle]
            pub trait Tr {
                fn f(&self) -> u32;
            }
            pub struct A;
            impl Tr for A {
                fn f(&self) -> u32 {
                    0
                }
            }
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        should_error = "keyword arguments should be one of 'decycle', 'module', 'recurse_level', 'support_infinite_cycle', 'unroll_traits', 'wrap_types', 'flatten_bounds'",
        should_spanned = "ranked",
        error_count = 1
    )]
    mod unknown_keyword {
        #[decycle::decycle(ranked)]
        mod m {
            #[decycle]
            pub trait Tr {
                fn f(&self) -> u32;
            }
            pub struct A;
            impl Tr for A {
                fn f(&self) -> u32 {
                    0
                }
            }
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        should_error = "`unroll_traits` applies to a `#[decycle]` module, not a trait",
        should_error = "write it on the enclosing `#[decycle] mod`",
        should_spanned = "#[decycle::decycle(unroll_traits)]"
    )]
    mod unroll_traits_on_a_trait {
        #[decycle::decycle(unroll_traits)]
        pub trait T {
            fn f(&self) -> usize;
        }

        fn main() {}
    }

    // The message names the keyword as it is written.
    #[subcrate(
        ::decycle,
        should_error = "`structural` applies to a `#[decycle]` module, not a trait",
        should_spanned = "#[decycle::decycle(structural)]"
    )]
    mod structural_on_a_trait {
        #[decycle::decycle(structural)]
        pub trait T {
            fn f(&self) -> usize;
        }

        fn main() {}
    }

    // `decycle::check(unroll_traits)` is `decycle::check`: it rejects a default on a generic
    // parameter, which `decycle::check(wrap_types)` allows.
    #[subcrate(
        ::decycle,
        should_error = "decycle: generic parameter `T` of #[decycle] trait `Ca` cannot have a default",
        should_spanned = "T = u8"
    )]
    mod check_unroll_traits {
        #[decycle::announce::announce(announce = ::decycle::announce, decycle::check(unroll_traits))]
        pub trait Ca<T = u8> {
            fn ca(&self, t: T) -> usize;
        }

        fn main() {}
    }

    // The warning points at the keyword, and `#[allow(deprecated)]` on the module silences it.
    // Only `old` warns: `quiet` has the same code.
    #[subcrate(
        ::decycle,
        should_error = "use of deprecated constant `old::_::structural`: `#[decycle(structural)]` is renamed `#[decycle(wrap_types)]`; the old name will be removed in a later release",
        should_not_error = "quiet::",
        should_spanned = "structural",
        error_count = 1
    )]
    mod structural_keyword_is_deprecated {
        #![deny(deprecated)]

        #[decycle::decycle(structural)]
        pub mod old {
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
                    if n == 0 {
                        0
                    } else {
                        A.step(n - 1) + 1
                    }
                }
            }
        }

        #[allow(deprecated)]
        #[decycle::decycle(structural)]
        pub mod quiet {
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
                    if n == 0 {
                        0
                    } else {
                        A.step(n - 1) + 1
                    }
                }
            }
        }

        fn main() {}
    }

    #[subcrate(
        ::decycle,
        should_error = "`decycle::check(structural)` is renamed `decycle::check(wrap_types)`; the old name will be removed in a later release",
        should_spanned = "structural",
        error_count = 1
    )]
    mod check_structural_is_deprecated {
        #![deny(deprecated)]

        #[decycle::announce::announce(announce = ::decycle::announce, decycle::check(structural))]
        pub trait Tr<T = u8> {
            fn tr(&self, t: T) -> usize;
        }

        fn main() {}
    }

    // The `unroll_traits` engine copies each trait of the cycle, so it needs the trait's
    // definition: a trait outside the module must be announced where it is defined (with
    // `#[decycle]` there), and `#[decycle] use` fetches it through the macro that announces it.
    // This one is not announced, so there is no such macro. The `wrap_types` engine takes the
    // same module (`tests/annotations.rs`).
    #[subcrate(
        ::decycle,
        should_error = "cannot find macro `Size` in this scope",
        error_count = 1
    )]
    mod unroll_traits_needs_an_announced_trait {
        pub trait Size {
            fn size(&self) -> usize;
        }

        #[decycle::decycle]
        mod m {
            #[decycle]
            use crate::Size;

            pub struct A(pub Option<Box<B>>);
            pub struct B(pub Option<Box<A>>);

            impl Size for A
            where
                B: Size,
            {
                fn size(&self) -> usize {
                    self.0.as_ref().map_or(0, |b| b.size()) + 1
                }
            }

            impl Size for B
            where
                A: Size,
            {
                fn size(&self) -> usize {
                    self.0.as_ref().map_or(0, |a| a.size()) + 1
                }
            }
        }

        fn main() {}
    }

    // rustc warns where a deprecated module itself is named, as here. A path through it to an item
    // (`decycle::ranked::process_module`) does not warn.
    #[subcrate(
        ::decycle,
        should_error = "use of deprecated module `decycle::ranked`: renamed `decycle::unroll_traits`",
        should_error = "use of deprecated module `decycle::structural`: renamed `decycle::wrap_types`",
        error_count = 2
    )]
    mod old_api_paths_are_deprecated {
        #![deny(deprecated)]

        #[allow(unused_imports)]
        use decycle::{ranked, structural};

        fn main() {}
    }
}

/// Programs that must compile, and run. Without a build script, subcrate can check only a case that
/// fails to compile, so these are plain modules of this test crate, and each has a `#[test]`.
mod pass {
    // A wrapped cyclic bound (`Box<Stmt>: Tr`) is peeled to the cycle member in it (`Stmt: Tr`), so
    // this compiles. It used to be rejected. The structural engine needs the container to forward
    // the trait instead (the `wrapped_bound_not_forwarded` case).
    mod ranked_wrapped_bound {
        // Nothing builds a `Stmt`: this program only has to compile.
        #![allow(dead_code)]

        use decycle::decycle;

        #[decycle]
        mod ast {
            #[decycle]
            pub trait Tr {
                fn f(&self) -> i64;
            }
            pub enum Stmt {
                Leaf(i64),
                Node(Box<Stmt>),
            }
            impl Tr for Stmt
            where
                Box<Stmt>: Tr,
            {
                fn f(&self) -> i64 {
                    match self {
                        Stmt::Leaf(n) => *n,
                        Stmt::Node(b) => b.f(),
                    }
                }
            }
        }

        #[test]
        fn compiles() {}
    }

    // With no cycle, `#[decycle(wrap_types)]` emits the module as it is, with no error. The ranked
    // engine rejects the same module (the `ranked_no_decycle_trait` case).
    mod structural_acyclic_is_silent {
        use decycle::decycle;

        #[decycle(wrap_types)]
        mod m {
            pub trait Ev {
                fn ev(&self) -> i64;
            }
            pub struct A;
            impl Ev for A {
                fn ev(&self) -> i64 {
                    0
                }
            }
        }

        #[test]
        fn runs() {
            use m::Ev;
            assert_eq!(m::A.ev(), 0);
        }
    }

    // Three finite shapes with a by-value generic parameter on a cyclic method. The growth check
    // must not reject them: a false positive rejects a working program.
    mod value_generic_no_growth {
        use decycle::decycle;

        pub trait Src {
            fn tick(&mut self) -> u32;
        }
        impl Src for u32 {
            fn tick(&mut self) -> u32 {
                *self
            }
        }
        impl<T: Src + ?Sized> Src for &mut T {
            fn tick(&mut self) -> u32 {
                (**self).tick()
            }
        }

        // (1) The value is moved along unchanged, so `S` never grows. One `&mut` is added once, at
        //     the entry (the test below), not at each level.
        #[decycle]
        mod moved_along {
            use super::Src;

            #[decycle]
            pub trait Eval {
                fn eval<S: Src>(src: S, depth: u32) -> u32;
            }

            pub struct A;
            pub struct B;

            impl Eval for A
            where
                B: Eval,
            {
                fn eval<S: Src>(mut src: S, depth: u32) -> u32 {
                    if depth == 0 {
                        return src.tick();
                    }
                    <B as Eval>::eval(src, depth - 1)
                }
            }
            impl Eval for B
            where
                A: Eval,
            {
                fn eval<S: Src>(mut src: S, depth: u32) -> u32 {
                    if depth == 0 {
                        return src.tick();
                    }
                    <A as Eval>::eval(src, depth - 1)
                }
            }
        }

        // (2) A reference is passed, but to a local of a fixed type, so the callee is
        //     `eval::<&mut u32>` at every level. The `: u32` annotations matter: taint follows
        //     `let` through method calls (`seed.tick()` is one), and the annotation names a type
        //     with no method generic in it, so the local is not tainted. Without them the check
        //     rejects this module, correctly by its own rule.
        #[decycle]
        mod ref_to_local {
            use super::Src;

            #[decycle]
            pub trait Eval {
                fn eval<S: Src>(seed: S, depth: u32) -> u32;
            }

            pub struct A;
            pub struct B;

            impl Eval for A
            where
                B: Eval,
            {
                fn eval<S: Src>(mut seed: S, depth: u32) -> u32 {
                    let mut local: u32 = seed.tick();
                    if depth == 0 {
                        return local;
                    }
                    <B as Eval>::eval(&mut local, depth - 1)
                }
            }
            impl Eval for B
            where
                A: Eval,
            {
                fn eval<S: Src>(mut seed: S, depth: u32) -> u32 {
                    let mut local: u32 = seed.tick();
                    if depth == 0 {
                        return local;
                    }
                    <A as Eval>::eval(&mut local, depth - 1)
                }
            }
        }

        // (3) The fix that the error recommends: the recursive method takes `&mut S` and reborrows,
        //     so `S` stays the same. The by-value method calls it once.
        #[decycle]
        mod by_reference {
            use super::Src;

            #[decycle]
            pub trait Eval {
                fn eval_stream<S: Src>(src: &mut S, depth: u32) -> u32;
                fn eval<S: Src>(mut src: S, depth: u32) -> u32 {
                    Self::eval_stream(&mut src, depth)
                }
            }

            pub struct A;
            pub struct B;

            impl Eval for A
            where
                B: Eval,
            {
                fn eval_stream<S: Src>(src: &mut S, depth: u32) -> u32 {
                    if depth == 0 {
                        return src.tick();
                    }
                    <B as Eval>::eval_stream(&mut *src, depth - 1)
                }
            }
            impl Eval for B
            where
                A: Eval,
            {
                fn eval_stream<S: Src>(src: &mut S, depth: u32) -> u32 {
                    if depth == 0 {
                        return src.tick();
                    }
                    <A as Eval>::eval_stream(&mut *src, depth - 1)
                }
            }
        }

        #[test]
        fn runs() {
            let mut n = 7u32;
            assert_eq!(<moved_along::A as moved_along::Eval>::eval(&mut n, 3), 7);
            assert_eq!(<ref_to_local::A as ref_to_local::Eval>::eval(&mut n, 3), 7);
            assert_eq!(<by_reference::A as by_reference::Eval>::eval(&mut n, 40), 7);
        }
    }

    // The growth check used to match a call by the method's name alone, and map its arguments by
    // their place in the caller's signature. So it rejected calls that do not grow `S`: another
    // trait's `eval` that takes `&S`, a free fn `eval`, and a UFCS call with a receiver, whose
    // arguments it shifted by one (the growth that this hid is the
    // `value_generic_growth_ufcs_receiver` case).
    mod value_generic_other_trait_call {
        use decycle::decycle;

        pub trait Src {
            fn tick(&self) -> u32;
        }
        impl Src for u32 {
            fn tick(&self) -> u32 {
                *self
            }
        }

        pub trait Aux {
            fn eval<S: Src>(&self, src: &S) -> u32;
        }
        pub struct Helper;
        impl Aux for Helper {
            fn eval<S: Src>(&self, src: &S) -> u32 {
                src.tick()
            }
        }

        pub fn eval<S: Src>(src: &S) -> u32 {
            src.tick() + 1
        }

        #[decycle]
        mod m {
            // Not renamed, so the calls below use the method's own name.
            use super::{eval, Aux, Helper, Src};

            #[decycle]
            pub trait Eval {
                fn eval<S: Src>(&self, src: S, depth: u32) -> u32;
            }

            pub struct A;
            pub struct B;

            impl Eval for A
            where
                B: Eval,
            {
                fn eval<S: Src>(&self, src: S, depth: u32) -> u32 {
                    if depth == 0 {
                        // Another trait's method, taking `S` by reference: no growth.
                        return Helper.eval(&src);
                    }
                    // UFCS with a receiver: `&B` is `args[0]`, `src` is `args[1]`.
                    <B as Eval>::eval(&B, src, depth - 1)
                }
            }

            impl Eval for B
            where
                A: Eval,
            {
                fn eval<S: Src>(&self, src: S, depth: u32) -> u32 {
                    if depth == 0 {
                        // The free function of the same name, also by reference: no growth.
                        return eval(&src);
                    }
                    A.eval(src, depth - 1)
                }
            }
        }

        #[test]
        fn runs() {
            use m::Eval as _;
            assert_eq!(m::A.eval(7u32, 0), 7);
            assert_eq!(m::A.eval(7u32, 1), 8);
            assert_eq!(m::A.eval(7u32, 4), 7);
            assert_eq!(m::B.eval(7u32, 2), 8);
        }
    }

    // The old keyword, `structural`, still gives the `wrap_types` engine. `#[allow(deprecated)]`
    // silences its warning (`engine_names::structural_keyword_is_deprecated`).
    mod structural_keyword_still_works {
        use decycle::decycle;

        #[allow(deprecated)]
        #[decycle(structural)]
        mod m {
            #[decycle]
            pub trait Loop {
                fn step(&self, n: u32) -> u32;
            }
            pub struct A;
            pub struct B;
            impl Loop for A
            where
                B: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        B.step(n - 1) + 1
                    }
                }
            }
            impl Loop for B
            where
                A: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        A.step(n - 1) + 1
                    }
                }
            }
        }

        #[test]
        fn runs() {
            use m::Loop as _;
            assert_eq!(m::A.step(1000), 1000);
        }
    }

    // The default engine, named.
    mod unroll_traits_keyword {
        use decycle::decycle;

        #[decycle(unroll_traits, recurse_level = 3)]
        mod m {
            #[decycle]
            pub trait Loop {
                fn step(&self, n: u32) -> u32;
            }
            pub struct A;
            pub struct B;
            impl Loop for A
            where
                B: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        B.step(n - 1) + 1
                    }
                }
            }
            impl Loop for B
            where
                A: Loop,
            {
                fn step(&self, n: u32) -> u32 {
                    if n == 0 {
                        0
                    } else {
                        A.step(n - 1) + 1
                    }
                }
            }
        }

        #[test]
        fn runs() {
            use m::Loop as _;
            assert_eq!(m::A.step(1000), 1000);
        }
    }
}
