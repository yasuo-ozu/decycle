//! The programmatic API of the default `unroll_traits` engine (`decycle::unroll_traits`). Most
//! users want the `#[decycle]` attribute. These entry points are for macro authors and tooling
//! built on decycle.
//!
//! The engine copies each trait of the cycle once per depth level (the ranked twin traits), and
//! each copy calls the level below, so no trait obligation is circular.

pub mod finalize;
pub(crate) mod helper;
mod nesting;
mod opt_out;
pub(crate) mod peel;
pub(crate) mod process_module;

pub use finalize::{check_trait, check_trait_structural};
pub use process_module::{process_module, process_module_at, process_module_with_graph};
