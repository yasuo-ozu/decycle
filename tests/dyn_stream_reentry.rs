//! The `&mut dyn Trait` erasure case: a cross-trait cycle that passes an already-erased stream
//! (`&mut (dyn Stream + '_)`, like an erased `&mut dyn ParseStream`). The stream param is not
//! generic, so re-entry crosses one fixed `&mut dyn` boundary, with no growing `Dup<…>` stream
//! type. Runs under both engines.
#![allow(dead_code)]

mod common;

/// A small stand-in for a `dyn ParseStream`-like trait: an object-safe trait erasing the stream.
pub trait Stream {
    fn advance(&mut self) -> Option<u8>;
}

dual_mod! {
    m {
        #[decycle]
        pub trait Ca {
            fn ca(&self, stream: &mut (dyn crate::Stream + '_), n: usize) -> usize;
        }
        #[decycle]
        pub trait Cb {
            fn cb(&self, stream: &mut (dyn crate::Stream + '_), n: usize) -> usize;
        }
        pub struct A;
        pub struct B;
        impl Ca for A
        where
            B: Cb,
        {
            fn ca(&self, stream: &mut (dyn crate::Stream + '_), n: usize) -> usize {
                if n == 0 { 0 } else { B.cb(stream, n - 1) + 1 }
            }
        }
        impl Cb for B
        where
            A: Ca,
        {
            fn cb(&self, stream: &mut (dyn crate::Stream + '_), n: usize) -> usize {
                if n == 0 { 0 } else { A.ca(stream, n - 1) + 1 }
            }
        }
    }
}

struct NullStream;
impl Stream for NullStream {
    fn advance(&mut self) -> Option<u8> {
        None
    }
}

#[test]
fn dyn_stream_reentry_is_unbounded() {
    on_both!(m, {
        let mut s = NullStream;
        assert_eq!(A.ca(&mut s, 2000), 2000);
    });
}
