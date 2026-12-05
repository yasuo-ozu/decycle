//! Compile-fail UI tests: programs that must NOT compile, each with the diagnostics it must produce.
//!
//! Every case is a `#[subcrate(::decycle, should_error = "..", should_spanned = "..")]` module that
//! `include!`s one fixture from `tests/ui/`. The `subcrate` crate turns each module into a `#[test]`
//! of the same name, which compiles the fixture as its own crate (with `rustc --emit=metadata`,
//! linked against this build of `decycle`) and checks what rustc reports:
//!
//! * `should_error = "text"`: compilation fails, and some error's rendered text (its notes and help
//!   included) contains `text`. Each one must hold.
//! * `should_spanned = "code"`: some diagnostic underlines exactly `code` (whitespace ignored).
//! * `should_not_error = "text"`: no error contains `text`. A few cases use it for what a fixture
//!   is about: an error that must not come back.
//! * `error_count = N`: exactly `N` errors. Only the cases whose fixture is about the number of
//!   errors give it.
//!
//! These are assertions, not snapshots: without `error_count`, an extra error still passes, and so
//! do a changed note and a span moved onto other code with the same text. Each case checks
//! decycle's own messages (and their help) in full, and rustc's messages by their headline, which
//! is what stays put across rustc releases.
//!
//! So the cases are not tied to one toolchain, and run in the ordinary `cargo test`; they were
//! checked on 1.96.0, 1.99.1, 1.100.0 and nightly 1.101. Where rustc's output differs between
//! versions, a case checks only what the versions share. `decycle_supertrait_path` is `E0283` on
//! the old trait solver and `E0275` on the next one, so it checks the obligation both name. A span
//! is compared as text, and nightly widens some of decycle's spans (proc-macro2 joins token spans
//! there), so a case names a span only where it is the same on stable and nightly.
//!
//! Run one case, a group, or all of them:
//!
//! ```text
//! cargo test --test ui ranked_floor_by_elimination
//! cargo test --test ui opt_out::
//! cargo test --test ui
//! ```
//!
//! A failing case prints the expectation that did not hold and rustc's full diagnostics, with
//! paths and line numbers into the fixture. To change an expectation, edit its module here; there
//! is nothing to re-bless.
//!
//! The fixtures' header comments are plain `//`: `include!` takes items only, and rejects inner doc
//! comments (`//!`).
//!
//! `subcrate` links each case against the `libdecycle-*.rlib` in the target directory that the
//! running rustc built, so one target directory can serve several toolchains. If a crate that
//! `decycle` depends on is still taken from another toolchain's build, the case fails with `E0514`
//! or `E0519` and says so; give each toolchain its own `CARGO_TARGET_DIR` then.
//!
//! The programs that must compile, and run, are `tests/ui/pass/*.rs`; each is its own test target
//! (`harness = false`, see `Cargo.toml`).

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
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/alter_macro_name_removed.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "`marker` was an option of `#[decycle]` on a trait, which was removed in 0.6",
        should_error = "nothing replaces it: `#[announce]` requires every path in the trait to resolve outside the defining module, so spell them absolutely (`crate::..`, `::krate::..`)",
        should_spanned = "marker"
    )]
    mod trait_marker_removed {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/trait_marker_removed.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "`marker` was an option of `#[decycle]` on a trait, which was removed in 0.6",
        should_error = "nothing replaces it: `#[announce]` requires every path in the trait to resolve outside the defining module, so spell them absolutely (`crate::..`, `::krate::..`)",
        should_spanned = "marker"
    )]
    mod trait_marker_generic_removed {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/trait_marker_generic_removed.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "`mock` was an option of `#[decycle]` on a trait, which was removed in 0.6",
        should_error = "announce the trait with `#[::decycle::announce::announce(announce = ::decycle::announce, mock = path::to::RealTrait)]`",
        should_spanned = "mock"
    )]
    mod trait_mock_removed {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/trait_mock_removed.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "`mock` was an option of `#[decycle]` on a trait, which was removed in 0.6",
        should_error = "announce the trait with `#[::decycle::announce::announce(announce = ::decycle::announce, mock = path::to::RealTrait)]`",
        should_spanned = "mock"
    )]
    mod trait_mock_generic_removed {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/trait_mock_generic_removed.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "`recurse_level` applies to a `#[decycle]` module, not a trait",
        should_error = "write it on the enclosing `#[decycle] mod`",
        should_spanned = "#[decycle::decycle(recurse_level = 3)]"
    )]
    mod trait_recurse_level_option {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/trait_recurse_level_option.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "`structural` applies to a `#[decycle]` module, not a trait",
        should_error = "write it on the enclosing `#[decycle] mod`",
        should_spanned = "#[decycle::decycle(structural)]"
    )]
    mod trait_structural_option {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/trait_structural_option.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "duplicate argument 'recurse_level'",
        should_spanned = "recurse_level"
    )]
    mod duplicate_arg {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/duplicate_arg.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "recurse_level must be at least 1",
        should_error = "at level 0 the delegating impl would dispatch straight to the rank floor",
        should_error = "overflow evaluating the requirement `X: A`",
        should_spanned = "#[decycle::decycle(recurse_level = 0)]"
    )]
    mod recurse_level_zero {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/recurse_level_zero.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "#[decycle] takes no arguments on an item inside a #[decycle] module",
        should_error = "engine options (`structural`, `recurse_level`, `support_infinite_cycle`) belong on the enclosing `#[decycle] mod`",
        should_error = "overflow evaluating the requirement `A: Tr`",
        should_error = "overflow evaluating the requirement `B: Tr`"
    )]
    mod inner_decycle_attr_args {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/inner_decycle_attr_args.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "#[decycle] takes no arguments on an item inside a #[decycle] module",
        should_error = "engine options (`structural`, `recurse_level`, `support_infinite_cycle`) belong on the enclosing `#[decycle] mod`",
        should_error = "overflow evaluating the requirement `A: Ev`",
        should_error = "overflow evaluating the requirement `B: Ev`"
    )]
    mod inner_decycle_use_args_structural {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/inner_decycle_use_args_structural.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "#[decycle] takes no arguments on an item inside a #[decycle] module",
        should_error = "engine options (`structural`, `recurse_level`, `support_infinite_cycle`) belong on the enclosing `#[decycle] mod`"
    )]
    mod duplicate_marker_args {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/duplicate_marker_args.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "#[decycle] takes no arguments on an item inside a #[decycle] module",
        should_error = "engine options (`structural`, `recurse_level`, `support_infinite_cycle`) belong on the enclosing `#[decycle] mod`"
    )]
    mod duplicate_marker_args_structural {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/duplicate_marker_args_structural.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "#[decycle] is already applied to this module"
    )]
    mod double_decycle_module {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/double_decycle_module.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "#[decycle] is already applied to this trait"
    )]
    mod double_decycle_trait {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/double_decycle_trait.rs"
        ));
    }
}

/// The `module = path` argument.
mod module_argument {
    use subcrate::subcrate;

    #[subcrate(
        ::decycle,
        should_error = "duplicate argument 'module'",
        should_spanned = "module"
    )]
    mod module_duplicate {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/module_duplicate.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "`module` is the path of a module, which takes no generic arguments",
        should_error = "write the module path alone: `module = crate::..::m`",
        should_spanned = "<u8>"
    )]
    mod module_generic_args {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/module_generic_args.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "`module` must name the module it is on: it ends in `other`, but the module is `m`",
        should_error = "write this module's own path, ending in `m`",
        should_spanned = "other"
    )]
    mod module_last_segment_mismatch {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/module_last_segment_mismatch.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "cannot find `nowhere` in",
        should_spanned = "nowhere",
        error_count = 2
    )]
    mod module_missing_path {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/module_missing_path.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "`module` must be the absolute path of this module",
        should_error = "start it at the crate root: `module = crate::..::m`",
        should_spanned = "self::m",
        error_count = 1
    )]
    mod module_not_absolute {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/module_not_absolute.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "`module` applies to a `#[decycle]` module, not a trait",
        should_error = "write it on the enclosing `#[decycle] mod`",
        should_spanned = "#[decycle::decycle(module = crate::T)]"
    )]
    mod module_on_trait {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/module_on_trait.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "cannot find type `__DecycleModule_",
        should_error = "in module `crate::a::r`",
        should_error = "in module `crate::a::s`",
        error_count = 2
    )]
    mod module_wrong_path {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/module_wrong_path.rs"
        ));
    }
}

/// `decycle::check` on an announced trait.
mod check {
    use subcrate::subcrate;

    #[subcrate(
        ::decycle,
        should_error = "`decycle::check` takes no argument, or `structural` (`decycle::check(structural)`)",
        should_spanned = "ranked"
    )]
    mod check_bad_argument {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/check_bad_argument.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "`decycle::check` applies to a trait definition"
    )]
    mod check_not_a_trait {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/check_not_a_trait.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "decycle: `async fn` in method `go` of #[decycle] trait `Fut` is not supported — its `impl Future` return is an opaque type, like a return-position `impl Trait`",
        should_error = "return a boxed future (`-> Pin<Box<dyn Future<Output = ..>>>`), or declare an associated type on the trait and return it",
        should_spanned = "async"
    )]
    mod check_async_fn {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/check_async_fn.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "decycle: `async fn` in method `go` of #[decycle] trait `Fut` is not supported — its `impl Future` return is an opaque type, like a return-position `impl Trait`",
        should_error = "return a boxed future (`-> Pin<Box<dyn Future<Output = ..>>>`), or declare an associated type on the trait and return it",
        should_spanned = "async"
    )]
    mod check_structural_async_fn {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/check_structural_async_fn.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "decycle: generic parameter `T` of #[decycle] trait `Ca` cannot have a default",
        should_error = "decycle re-spells every use of `Ca` with a synthesized rank argument inserted into the argument list the user WROTE, so each use site has to spell every parameter; a default lets a use site leave `T` out, and that expands to a rank-lowered path with too few arguments. Drop the `= u8` and write `T` at every use site.",
        should_spanned = "T = u8"
    )]
    mod check_default_param {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/check_default_param.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "decycle: return-position `impl Trait` in method `ca` of #[decycle] trait `Ca` is not supported",
        should_error = "declare an associated type on the trait and return it instead (e.g. `type Output; fn m(&self) -> Self::Output`)",
        should_spanned = "-> impl ::core::iter::Iterator<Item = u8>"
    )]
    mod check_impl_trait_return {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/check_impl_trait_return.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "decycle: return-position `impl Trait` in method `ca` of #[decycle] trait `Ca` is not supported",
        should_error = "declare an associated type on the trait and return it instead (e.g. `type Output; fn m(&self) -> Self::Output`)",
        should_error = "decycle: cannot build unbounded re-entry (`support_infinite_cycle = true`) for method `ca`: it returns `impl Trait`, whose erased fn-pointer type is not nameable. Return a concrete or boxed type (e.g. `Box<dyn Trait>`), or set `support_infinite_cycle = false` for this cycle.",
        should_spanned = "-> impl ::core::iter::Iterator<Item = u8>"
    )]
    mod check_impl_trait_return_used {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/check_impl_trait_return_used.rs"
        ));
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
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/ranked_bodyless_module.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "file not found for module `m`",
        should_error = "#[decycle] requires an inline module with at least one item",
        should_spanned = "#[decycle(structural)]",
        should_spanned = "mod m;"
    )]
    mod structural_bodyless_module {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/structural_bodyless_module.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "#[decycle] is not supported in nested modules"
    )]
    mod nested_module {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/nested_module.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "#[decycle] is not supported in nested modules",
        should_spanned = "#[decycle::decycle]"
    )]
    mod structural_nested_module {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/structural_nested_module.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "#[decycle] is not supported in nested modules",
        should_spanned = "#[decycle]"
    )]
    mod structural_nested_marker {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/structural_nested_marker.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "macro is not supported in #[decycle] module",
        should_error = "cannot find macro `stray_macro` in this scope",
        should_spanned = "stray_macro!();"
    )]
    mod ranked_module_macro {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/ranked_module_macro.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "cannot detect traits nor `use` statement annotated with #[decycle]",
        should_spanned = "#[decycle]"
    )]
    mod ranked_no_decycle_trait {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/ranked_no_decycle_trait.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "place it inside module annotated with #[decycle]",
        should_spanned = "#[decycle::decycle]"
    )]
    mod use_outside {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/use_outside.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "unsupported item in an impl of a #[decycle] trait",
        should_error = "cannot find macro `some_unsupported_macro` in this scope",
        should_error = "overflow evaluating the requirement `A: m::Loop`",
        should_error = "overflow evaluating the requirement `B: m::Loop`",
        should_spanned = "some_unsupported_macro!();"
    )]
    mod unsupported_impl_item {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/unsupported_impl_item.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "#[decycle] is not supported on a trait alias",
        should_error = "trait aliases are experimental",
        should_spanned = "CaAlias"
    )]
    mod trait_alias {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/trait_alias.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "#[decycle] is not supported on a trait alias",
        should_error = "trait aliases are experimental",
        should_spanned = "CaAlias"
    )]
    mod structural_trait_alias {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/structural_trait_alias.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "paths with multiple super segments are not supported inside #[decycle] modules; use crate::-rooted paths",
        should_error = "cannot find function `helper` in module `super::super`",
        should_error = "overflow evaluating the requirement `A: m::Loop`",
        should_error = "overflow evaluating the requirement `B: m::Loop`",
        should_spanned = "super::super::helper"
    )]
    mod super_super_path {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/super_super_path.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "decycle: a `super::`/`self::`-rooted path inside a macro invocation is not supported in a #[decycle] impl body",
        should_error = "decycle re-emits this impl inside a generated helper module, where the path would silently name a different item — and a macro's tokens cannot be rewritten safely. Use a `crate::`-rooted path instead, or bind the item to a name outside the macro first.",
        should_error = "overflow evaluating the requirement `A: Tr`",
        should_error = "overflow evaluating the requirement `B: Tr`",
        should_spanned = "super"
    )]
    mod super_path_in_macro {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/super_path_in_macro.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "decycle: a `use super::…;` / `use self::…;` inside a #[decycle] impl body is not supported",
        should_error = "decycle re-emits this impl inside a generated helper module, where the import would silently resolve against a different module. Use a `crate::`-rooted import instead, or move it out to the module level.",
        should_error = "overflow evaluating the requirement `A: Tr`",
        should_error = "overflow evaluating the requirement `B: Tr`",
        should_spanned = "super"
    )]
    mod super_use_in_impl_body {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/super_use_in_impl_body.rs"
        ));
    }
}

/// `#[decycle] use` of announced traits.
mod uses {
    use subcrate::subcrate;

    #[subcrate(::decycle, should_error = "#[decycle] use: `NotTrait!` is not a trait")]
    mod decycle_use_not_a_trait {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/decycle_use_not_a_trait.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "`Base` is a trait path, and a Repeater carries types only",
        should_error = "write `Base` with an absolute path (`crate::Base` for this crate, `::other::Base` for another crate)",
        should_spanned = "Base"
    )]
    mod decycle_use_repeater_error {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/decycle_use_repeater_error.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "glob is not supported in #[decycle] use",
        should_spanned = "*"
    )]
    mod ranked_glob_use {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/ranked_glob_use.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "glob is not supported in #[decycle] use",
        should_spanned = "*"
    )]
    mod structural_glob_use {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/structural_glob_use.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "glob is not supported in #[decycle] use",
        should_error = "overflow evaluating the requirement `A: Tr`",
        should_error = "overflow evaluating the requirement `B: Tr`",
        should_spanned = "*"
    )]
    mod marker_args_after_glob_use {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/marker_args_after_glob_use.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "#[decycle] use: the stand-in `Sz` is reached under a name other than `Size`, the trait it stands in for, and is not renamed",
        should_error = "the module's `impl Size for ..` is matched to the trait by name, so give the `use` that name: `#[decycle] use path::to::Sz as Size;` (the real trait must be in scope under that name too, unless the stand-in imports it)",
        should_error = "overflow evaluating the requirement `Node: Size`",
        should_error = "overflow evaluating the requirement `Leaf: Size`"
    )]
    mod mock_stand_in_name_mismatch {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/mock_stand_in_name_mismatch.rs"
        ));
    }
}

/// Trait and method shapes the engines reject.
mod signatures {
    use subcrate::subcrate;

    #[subcrate(
        ::decycle,
        should_error = "decycle: `async fn` in method `ev` of #[decycle] trait `Ev` is not supported — its `impl Future` return is an opaque type, like a return-position `impl Trait`",
        should_error = "return a boxed future (`-> Pin<Box<dyn Future<Output = ..>>>`), or declare an associated type on the trait and return it",
        should_error = "overflow evaluating the requirement `A: Ev`",
        should_error = "overflow evaluating the requirement `B: Ev`",
        should_spanned = "async"
    )]
    mod async_fn_ranked {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/async_fn_ranked.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "decycle: `async fn` in method `ev` of a #[decycle] cycle is not supported — its `impl Future` return can't be threaded through the rank rewrite",
        should_error = "return a boxed future (`-> Pin<Box<dyn Future<Output = ..>>>`) instead",
        should_error = "overflow evaluating the requirement `A: Ev`",
        should_error = "overflow evaluating the requirement `B: Ev`",
        should_spanned = "async"
    )]
    mod async_fn_ranked_announced {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/async_fn_ranked_announced.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "#[decycle(structural)]: `async fn` is not supported — the returned future is an opaque type the layout cast cannot reinterpret. Return a boxed future (`-> Pin<Box<dyn Future<Output = ..>>>`) instead.",
        should_error = "cannot find attribute `decycle` in this scope",
        should_error = "overflow evaluating the requirement `A: Ev`",
        should_spanned = "async"
    )]
    mod async_fn_structural {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/async_fn_structural.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "decycle: return-position `impl Trait` in method `ca` of #[decycle] trait `Ca` is not supported",
        should_error = "declare an associated type on the trait and return it instead (e.g. `type Output; fn m(&self) -> Self::Output`)",
        should_error = "overflow evaluating the requirement `A: Ca`",
        should_error = "overflow evaluating the requirement `B: Cb`",
        should_spanned = "-> impl Iterator<Item = u8>"
    )]
    mod ranked_impl_trait_return {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/ranked_impl_trait_return.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "decycle: return-position `impl Trait` in method `ca` of #[decycle] trait `Ca` is not supported",
        should_error = "declare an associated type on the trait and return it instead (e.g. `type Output; fn m(&self) -> Self::Output`)",
        should_error = "overflow evaluating the requirement `A: Ca`",
        should_error = "overflow evaluating the requirement `B: Cb`",
        should_spanned = "-> impl std::fmt::Debug"
    )]
    mod ranked_impl_trait_return_bounded {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/ranked_impl_trait_return_bounded.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "#[decycle(structural)]: return-position `impl Trait` is not supported — an opaque return type the layout cast cannot reinterpret. Declare an associated type and return it instead (e.g. `type Output; fn m(&self) -> Self::Output`), or return a concrete/boxed type.",
        should_error = "cannot find attribute `decycle` in this scope",
        should_error = "overflow evaluating the requirement `A: Ev`",
        should_spanned = "-> impl std::fmt::Debug"
    )]
    mod structural_impl_trait_return {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/structural_impl_trait_return.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "decycle: generic parameter `N` of #[decycle] trait `Ca` cannot have a default",
        should_error = "decycle re-spells every use of `Ca` with a synthesized rank argument inserted into the argument list the user WROTE, so each use site has to spell every parameter; a default lets a use site leave `N` out, and that expands to a rank-lowered path with too few arguments. Drop the `= 4` and write `N` at every use site.",
        should_error = "overflow evaluating the requirement `A: Ca`",
        should_error = "overflow evaluating the requirement `B: Cb`",
        should_spanned = "const N: usize = 4"
    )]
    mod ranked_trait_default_const_param {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/ranked_trait_default_const_param.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "decycle: generic parameter `T` of #[decycle] trait `Ca` cannot have a default",
        should_error = "decycle re-spells every use of `Ca` with a synthesized rank argument inserted into the argument list the user WROTE, so each use site has to spell every parameter; a default lets a use site leave `T` out, and that expands to a rank-lowered path with too few arguments. Drop the `= u8` and write `T` at every use site.",
        should_error = "overflow evaluating the requirement `A: Ca`",
        should_error = "overflow evaluating the requirement `B: Cb`",
        should_spanned = "T = u8"
    )]
    mod ranked_trait_default_type_param {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/ranked_trait_default_type_param.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "decycle: `#[cfg]`/`#[cfg_attr]` on trait method `ev` inside a #[decycle] cycle is not supported",
        should_error = "gate the whole `impl` or type with the `#[cfg]` instead of the individual method",
        should_error = "overflow evaluating the requirement `L: Ev`",
        should_error = "overflow evaluating the requirement `R: Ev`"
    )]
    mod cfg_on_trait_method {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/cfg_on_trait_method.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "decycle: `#[track_caller]` on method `ev` in an unbounded #[decycle] cycle is not supported — the re-entry fn-pointer indirection loses the caller location past the recursion floor",
        should_error = "use `#[decycle(structural)]`, or set `support_infinite_cycle = false`",
        should_error = "overflow evaluating the requirement `L: Ev`",
        should_error = "overflow evaluating the requirement `R: Ev`",
        should_spanned = "#[track_caller]"
    )]
    mod track_caller_unbounded {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/track_caller_unbounded.rs"
        ));
    }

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
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/fn_sugar_bound.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "associated-type constraints in #[decycle] impl where-clauses are only supported on `Self` or the impl's own type parameters",
        should_error = "use `Self` or one of this `impl`'s own type parameters, such as `T`",
        should_spanned = "MyTrait<'b, MyTrait = T, T = T>"
    )]
    mod bad_bounds {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/bad_bounds.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "infinite recursive definition: `type Assoc = ...` referencing `Self` with #[decycle] trait bound",
        should_error = "associated type `Assoc` has a bound on a #[decycle] trait, and this assignment references `Self`, creating a cycle in the ranking mechanism",
        should_error = "overflow evaluating the requirement `S: Bar`",
        should_spanned = "Self"
    )]
    mod assoc_type_self {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/assoc_type_self.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "infinite recursive definition: `type Assoc = ...` referencing `Self` with #[decycle] trait bound",
        should_error = "associated type `Assoc` has a bound on a #[decycle] trait, and this assignment references `Self`, creating a cycle in the ranking mechanism",
        should_error = "the trait bound `std::boxed::Box<A>: m::Loop` is not satisfied",
        should_error = "overflow evaluating the requirement `A: m::Loop`",
        should_spanned = "Box<Self>"
    )]
    mod assoc_type_box_self {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/assoc_type_box_self.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "#[decycle(structural)]: only `&dyn Fn(..)` trait objects mentioning `Self` can be forwarded. `FnMut`/`FnOnce`, additional bounds such as `+ Send`, and user traits mentioning `Self` would need a vtable for a trait that does not exist after `Self` is substituted. Take a `&dyn Fn(&Self)` (rebuilt by coercion) or a `fn(&Self)` pointer instead — a method-level generic parameter does NOT work here, because its bound would mention `Self` and this engine emits the method on two different `Self` types. (The ranked engine, `#[decycle]`, supports the generic form.)",
        should_error = "cannot find attribute `decycle` in this scope",
        should_error = "overflow evaluating the requirement `A: Vis`"
    )]
    mod structural_dyn_fnmut_self_arg {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/structural_dyn_fnmut_self_arg.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "#[decycle(structural)]: an argument-position `impl Trait` that mentions `Self` (e.g. `impl Fn(&Self)`) is not supported — its cast target is unnameable. Use a concrete form the layout cast can reinterpret: `fn(&Self)` or `&dyn Fn(&Self)`.",
        should_error = "cannot find attribute `decycle` in this scope",
        should_error = "overflow evaluating the requirement `A: Tr`",
        should_spanned = "impl Fn(&Self) -> i64"
    )]
    mod structural_impl_fn_self_arg {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/structural_impl_fn_self_arg.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "#[decycle(structural)]: an argument-position `impl Trait` that mentions `Self` (e.g. `impl Fn(&Self)`) is not supported — its cast target is unnameable. Use a concrete form the layout cast can reinterpret: `fn(&Self)` or `&dyn Fn(&Self)`.",
        should_error = "cannot find attribute `decycle` in this scope",
        should_error = "overflow evaluating the requirement `A: Tr`",
        should_error = "overflow evaluating the requirement `B: Tr`",
        should_spanned = "Option<impl Fn(&Self) -> u32>"
    )]
    mod structural_nested_impl_trait_self_arg {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/structural_nested_impl_trait_self_arg.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "#[decycle(structural)]: a method-level generic bound that mentions `Self` (e.g. `F: Fn(&Self)`) is not supported — the method is emitted both on the generated terminator (where `Self` is the terminator type) and, as the body holder, for the natural type, so one `F` would have to satisfy the bound at both. Take a concrete form the layout cast can reinterpret instead: `fn(&Self)` or `&dyn Fn(&Self)` (or use the ranked engine, `#[decycle]`, which supports the generic form).",
        should_error = "cannot find attribute `decycle` in this scope",
        should_error = "overflow evaluating the requirement `A: Vis`",
        should_spanned = "F: Fn(&Self) -> i64",
        should_not_error = "E0277"
    )]
    mod structural_method_generic_self_bound {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/structural_method_generic_self_bound.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "#[decycle(structural)]: a method-level generic bound that mentions `Self` (e.g. `F: Fn(&Self)`) is not supported — the method is emitted both on the generated terminator (where `Self` is the terminator type) and, as the body holder, for the natural type, so one `F` would have to satisfy the bound at both. Take a concrete form the layout cast can reinterpret instead: `fn(&Self)` or `&dyn Fn(&Self)` (or use the ranked engine, `#[decycle]`, which supports the generic form).",
        should_error = "cannot find attribute `decycle` in this scope",
        should_error = "overflow evaluating the requirement `A: Vis`",
        should_spanned = "F: Fn(&Self) -> i64"
    )]
    mod structural_method_where_self_bound {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/structural_method_where_self_bound.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "#[decycle(structural)]: a method-level generic bound that mentions `Self` (e.g. `F: Fn(&Self)`) is not supported — the method is emitted both on the generated terminator (where `Self` is the terminator type) and, as the body holder, for the natural type, so one `F` would have to satisfy the bound at both. Take a concrete form the layout cast can reinterpret instead: `fn(&Self)` or `&dyn Fn(&Self)` (or use the ranked engine, `#[decycle]`, which supports the generic form).",
        should_error = "cannot find attribute `decycle` in this scope",
        should_error = "overflow evaluating the requirement `A: Tr`",
        should_error = "overflow evaluating the requirement `B: Tr`",
        should_spanned = "F: Fam<Assoc<Self> = u8>"
    )]
    mod structural_method_gat_binding_self_bound {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/structural_method_gat_binding_self_bound.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "#[decycle(structural)]: this signature spells the concrete self type `A` where the trait's declaration may say `Self`, and the trait is `use`-imported so decycle cannot check which it is. Spell `Self` here (the two mean the same inside this impl, but only `Self` carries over to the generated terminator impl), or move the trait declaration into this module.",
        should_error = "cannot find attribute `decycle` in this scope",
        should_error = "overflow evaluating the requirement `A: Vis`",
        should_spanned = "&A"
    )]
    mod structural_imported_trait_concrete_self {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/structural_imported_trait_concrete_self.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "the size for values of type `str` cannot be known at compilation time",
        should_spanned = "Self",
        should_not_error = "&#[decycle]"
    )]
    mod ranked_self_span_unsized {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/ranked_self_span_unsized.rs"
        ));
    }
}

/// Names spelled by a path opt out of the cycle; wrappers and peeled bounds.
mod opt_out {
    use subcrate::subcrate;

    #[subcrate(
        ::decycle,
        should_error = "decycle: `crate::m::B` names `B` of this module by its path, so this bound is left as written, but `B`'s impl of `Loop` leads back to this impl (`A` → `B` → `A`): rustc cannot prove that cycle (E0275)",
        should_error = "write `B` to make the bound part of the cycle decycle breaks",
        should_spanned = "crate::m::B",
        should_not_error = "LoopRanked"
    )]
    mod module_absolute_bound {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/module_absolute_bound.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "decycle: `crate::m::C` names `C` of this module by its path, so this bound is left as written, but `C`'s impl of `Loop` leads back to this impl (`A` → `C` → `A`): rustc cannot prove that cycle (E0275)",
        should_error = "write `C` to make the bound part of the cycle decycle breaks",
        should_spanned = "crate::m::C"
    )]
    mod module_absolute_bound_own_wrapper {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/module_absolute_bound_own_wrapper.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "type annotations needed",
        should_error = "multiple `impl`s satisfying `C: ranked_traits"
    )]
    mod module_absolute_bound_peeled {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/module_absolute_bound_peeled.rs"
        ));
    }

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
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/module_absolute_bound_several.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "overflow evaluating the requirement `A: m::Loop`",
        should_error = "overflow evaluating the requirement `B: m::Loop`"
    )]
    mod module_absolute_bound_structural {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/module_absolute_bound_structural.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "decycle: `super::m::C` names `C` of this module by its path, so this bound is left as written, but `C`'s impl of `Loop` leads back to this impl (`A` → `C` → `A`): rustc cannot prove that cycle (E0275)",
        should_error = "write `C` to make the bound part of the cycle decycle breaks",
        should_spanned = "super::m::C"
    )]
    mod module_absolute_bound_super {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/module_absolute_bound_super.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "overflow evaluating the requirement `m::Term: m::Eval`",
        should_error = "overflow evaluating the requirement `m::Expr: m::Eval`"
    )]
    mod self_type_path {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/self_type_path.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "overflow evaluating the requirement `m::Expr: Eval`",
        should_error = "overflow evaluating the requirement `Term: Eval`"
    )]
    mod self_type_path_structural {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/self_type_path_structural.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "overflow evaluating the requirement `m::A: Loop`",
        should_error = "overflow evaluating the requirement `B: Loop`"
    )]
    mod trait_path_impl {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/trait_path_impl.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "overflow evaluating the requirement `A: Loop`",
        should_error = "overflow evaluating the requirement `B: Loop`"
    )]
    mod trait_path_impl_structural {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/trait_path_impl_structural.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "overflow evaluating the requirement `A: Loop`",
        should_error = "overflow evaluating the requirement `B: Loop`"
    )]
    mod trait_path_bound_structural {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/trait_path_bound_structural.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "cannot find crate `Ca` in the list of imported crates"
    )]
    mod ranked_leading_colon_bound {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/ranked_leading_colon_bound.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "cannot find crate `Ca` in the list of imported crates",
        should_error = "the trait bound `m::B: m::Ca` is not satisfied"
    )]
    mod ranked_leading_colon_impl {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/ranked_leading_colon_impl.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "the trait bound `Vec<other::Stmt>: m::Tr` is not satisfied",
        should_spanned = "Vec<crate::other::Stmt>: Tr",
        should_not_error = "other::Stmt: TrRanked"
    )]
    mod peel_foreign_last_segment {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/peel_foreign_last_segment.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "decycle: this cyclic bound's target is not a type the ranked engine can rank-lower — its head is a container or non-cycle type (e.g. `Box<Stmt>`), so the ranked chain has no floor impl to descend through",
        should_error = "use `#[decycle(structural)]` (it forwards a wrapped bound via a blanket `impl<T: Tr> Tr for Box<T>`), spell the trait bare to state the bound as a premise on the original trait, or bound a bare cycle type instead",
        should_error = "the trait bound `other::Stmt: Tr` is not satisfied",
        should_spanned = "crate::other::Stmt",
        should_not_error = "other::Stmt: TrRanked"
    )]
    mod self_qualified_foreign_last_segment {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/self_qualified_foreign_last_segment.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "the trait bound `std::boxed::Box<__DecycleElem>: Tr` is not satisfied",
        should_error = "required by a bound in `stripped_wrapped_bound_needs_its_container_to_forward_the_trait`",
        should_spanned = "Box<Stmt>"
    )]
    mod wrapped_bound_not_forwarded {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/wrapped_bound_not_forwarded.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "no method named `step` found for tuple `(B, Leaf)` in the current scope"
    )]
    mod wrapper_outside_method {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/wrapper_outside_method.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "conflicting implementations of trait `ranked_traits",
        should_error = "for type `Leaf`"
    )]
    mod wrapper_bridge_outside_alias {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/wrapper_bridge_outside_alias.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "`m::Expr: ranked_traits",
        should_spanned = "base"
    )]
    mod decycle_supertrait_path {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/decycle_supertrait_path.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "type annotations needed",
        should_error = "multiple `impl`s satisfying `m::Expr: ranked_traits"
    )]
    mod ranked_floor_by_elimination {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/ranked_floor_by_elimination.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "type annotations needed",
        should_error = "multiple `impl`s satisfying `(B, Leaf): ranked_traits"
    )]
    mod ranked_floor_by_elimination_tuple {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/ranked_floor_by_elimination_tuple.rs"
        ));
    }
}

/// Cycles that grow, in a bound or in an instantiation.
mod growth {
    use subcrate::subcrate;

    #[subcrate(
        ::decycle,
        should_error = "decycle: the cyclic where-bounds reachable from this impl never close — after 1000 distinct obligations the walk is still growing (currently proving `__DecycleNat_A_m < Vec < Vec < Vec < Vec < Vec < Vec < Vec <…: Tr<…>`); a bound's type argument grows along a cycle edge (a non-regular bound such as `A<Vec<X>>: Tr` on `impl<X> Tr for A<X>`), which no engine can break — rustc itself cannot monomorphize it",
        should_error = "make every cycle edge re-state the same instantiation (only the impl's own type parameters, unchanged, in the bound's arguments), or erase the growing argument behind one fixed type (e.g. a `&mut dyn …` stream) at the recursion boundary",
        should_spanned = "A<X>"
    )]
    mod growing_cyclic_bound {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/growing_cyclic_bound.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "decycle: this recursive call reborrows `eval`'s own by-value generic parameter, so each level instantiates it one `&mut` deeper (`eval::<S>` → `eval::<&mut S>` → `eval::<&mut &mut S>` → …). The obligation cycle is breakable; this instantiation cycle is not — the growth is in the monomorphisation, and no engine can close it (rustc reports it as \"reached the recursion limit while instantiating\", or as an E0275 against whatever blanket impl `&mut _` needs).",
        should_error = "overflow evaluating the requirement `A: Eval`",
        should_error = "overflow evaluating the requirement `B: Eval`"
    )]
    mod value_generic_growth_ranked {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/value_generic_growth_ranked.rs"
        ));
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
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/value_generic_growth_structural.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "decycle: this recursive call reborrows `parse`'s own by-value generic parameter, so each level instantiates it one `&mut` deeper (`parse::<S>` → `parse::<&mut S>` → `parse::<&mut &mut S>` → …). The obligation cycle is breakable; this instantiation cycle is not — the growth is in the monomorphisation, and no engine can close it (rustc reports it as \"reached the recursion limit while instantiating\", or as an E0275 against whatever blanket impl `&mut _` needs).",
        should_error = "overflow evaluating the requirement `m::Expr: m::Parse`",
        should_error = "overflow evaluating the requirement `m::Stmt: m::Parse`"
    )]
    mod value_generic_growth_apit {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/value_generic_growth_apit.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "decycle: this recursive call reborrows `eval`'s own by-value generic parameter, so each level instantiates it one `&mut` deeper (`eval::<S>` → `eval::<&mut S>` → `eval::<&mut &mut S>` → …). The obligation cycle is breakable; this instantiation cycle is not — the growth is in the monomorphisation, and no engine can close it (rustc reports it as \"reached the recursion limit while instantiating\", or as an E0275 against whatever blanket impl `&mut _` needs).",
        should_error = "overflow evaluating the requirement `A: Eval`",
        should_error = "overflow evaluating the requirement `B: Eval`"
    )]
    mod value_generic_growth_ufcs_receiver {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/value_generic_growth_ufcs_receiver.rs"
        ));
    }

    #[subcrate(
        ::decycle,
        should_error = "decycle: this recursive call reborrows `eval`'s own by-value generic parameter, so each level instantiates it one `&mut` deeper (`eval::<S>` → `eval::<&mut S>` → `eval::<&mut &mut S>` → …). The obligation cycle is breakable; this instantiation cycle is not — the growth is in the monomorphisation, and no engine can close it (rustc reports it as \"reached the recursion limit while instantiating\", or as an E0275 against whatever blanket impl `&mut _` needs).",
        should_error = "cannot find attribute `decycle` in this scope",
        should_error = "overflow evaluating the requirement `A: Eval`",
        should_error = "overflow evaluating the requirement `B: Eval`",
        should_spanned = "&mut src"
    )]
    mod value_generic_growth_before_marker_args_structural {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/ui/value_generic_growth_before_marker_args_structural.rs"
        ));
    }
}
