//! `decycle::check` applies to a trait definition.
#[decycle::announce::announce(announce = ::decycle::announce, decycle::check)]
pub struct S {
    pub a: u8,
}

fn main() {}
