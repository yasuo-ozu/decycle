//! Generated-name helpers.
//!
//! Every generated identifier ends in a per-expansion nonce, so it never collides with a user
//! identifier. The nonce is a hash of the module tokens. It is the same for all names in one
//! expansion, so names that refer to each other agree.

use super::*;

pub(crate) fn make_nonce(seed: &TokenStream) -> u64 {
    crate::identity_to_u64(&seed.to_string())
}

/// The terminator type name for a cycle member: `__MTerm_<nonce>`.
pub(crate) fn term_ident(member: &str, nonce: u64) -> Ident {
    crate::suffixed_ident(&format!("__{member}Term_"), nonce)
}

/// The layout-cast helper fn name: `__decycle_cast_<nonce>`.
pub(crate) fn cast_ident(nonce: u64) -> Ident {
    crate::suffixed_ident("__decycle_cast_", nonce)
}

/// The body-holding local trait name: `__DecycleBody_<nonce>`.
pub(crate) fn body_ident(nonce: u64) -> Ident {
    crate::suffixed_ident("__DecycleBody_", nonce)
}

/// The body-holding local method name: `__run_<nonce>`.
pub(crate) fn run_ident(nonce: u64) -> Ident {
    crate::suffixed_ident("__run_", nonce)
}

/// The placeholder element type in a forwarding assertion. It lives inside a `const _ {}` block,
/// so it needs no nonce. A readable name keeps the error readable:
/// `the trait bound Box<__DecycleElem>: Tr is not satisfied`.
pub(crate) fn memberx_ident() -> Ident {
    Ident::new("__DecycleElem", Span::call_site())
}

/// The size-guard helper type of the layout cast: `__DecycleSizeGuard_<nonce>`.
pub(crate) fn sizeguard_ident(nonce: u64) -> Ident {
    crate::suffixed_ident("__DecycleSizeGuard_", nonce)
}
