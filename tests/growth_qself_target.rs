//! The value-generic growth check reads an impl's self type as the engines do. A qualified-self
//! type (`impl Eval for <Q as P>::Out`) or a path (`impl Eval for crate::other::Out`) is not a cycle
//! member, even if its last segment (`Out`) names one, so the check skips its methods. Its method
//! below reborrows its by-value param into the cycle's method, which the check rejects in a
//! member's impl. The instantiations stop at `&mut S`, since the members take theirs by value. (The
//! ranked engine adopts the qualified-self impl with the cycle's, so it states the `B: Eval` it
//! calls through. The path is the opt-out, so that impl is left as written.)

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

pub trait P {
    type Out;
}
pub struct Q;
pub mod other {
    pub struct Out;
}
impl P for Q {
    type Out = other::Out;
}

macro_rules! module {
    ($m:ident [$($args:tt)*] $($target:tt)+) => {
        #[decycle::decycle($($args)*)]
        pub mod $m {
            use crate::Src;

            #[decycle]
            pub trait Eval {
                fn eval<S: Src>(src: S, depth: u32) -> u32;
            }

            pub struct Out;
            pub struct B;

            impl Eval for Out
            where
                B: Eval,
            {
                fn eval<S: Src>(src: S, depth: u32) -> u32 {
                    if depth == 0 {
                        0
                    } else {
                        <B as Eval>::eval(src, depth - 1) + 1
                    }
                }
            }

            impl Eval for B
            where
                Out: Eval,
            {
                fn eval<S: Src>(mut src: S, depth: u32) -> u32 {
                    if depth == 0 {
                        src.tick()
                    } else {
                        <Out as Eval>::eval(src, depth - 1) + 10
                    }
                }
            }

            impl Eval for $($target)+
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
        }
    };
}

module!(ranked [] <crate::Q as crate::P>::Out);
module!(structural[structural] <crate::Q as crate::P>::Out);
// The growth check used to read this self type by its last segment, as the member `Out`, and
// rejected the module.
module!(ranked_path [] crate::other::Out);
module!(structural_path[structural] crate::other::Out);

#[test]
fn a_qualified_self_or_path_impl_is_not_a_member() {
    // other::Out → B (11 levels of 10 and 1, alternating) → … → B at depth 0 ticks 7.
    fn reference(depth: u32) -> u32 {
        if depth == 0 {
            7
        } else {
            b(depth - 1)
        }
    }
    fn b(depth: u32) -> u32 {
        if depth == 0 {
            7
        } else {
            out(depth - 1) + 10
        }
    }
    fn out(depth: u32) -> u32 {
        if depth == 0 {
            0
        } else {
            b(depth - 1) + 1
        }
    }
    for depth in [0, 1, 2, 3, 10, 41] {
        assert_eq!(
            <other::Out as ranked::Eval>::eval(7u32, depth),
            reference(depth),
            "ranked({depth})"
        );
        assert_eq!(
            <other::Out as structural::Eval>::eval(7u32, depth),
            reference(depth),
            "structural({depth})"
        );
        assert_eq!(
            <other::Out as ranked_path::Eval>::eval(7u32, depth),
            reference(depth),
            "ranked_path({depth})"
        );
        assert_eq!(
            <other::Out as structural_path::Eval>::eval(7u32, depth),
            reference(depth),
            "structural_path({depth})"
        );
    }
}
