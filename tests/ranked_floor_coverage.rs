//! Runs past the floor of the ranked engine whose re-entry fn the frame that reaches the floor
//! cannot register. Each used to compile and then panic there ("re-entry fn not registered before
//! the floor was reached"). Now another frame registers the fn first: here the frame naming a
//! wrapper under `for<..>`.
//!
//! Each run is on a thread of its own: the registry is per thread, and a slot that a run creates
//! stays after it, so a later run on the same thread could pass where the first one panics.

// A cycle through a wrapper the module implements, bounded under `for<..>`, with the parts'
// premises written by hand. `List` names the wrapper, and registers the chain below it:
// `&'r Item`, `Item`, `&'r Open` and `&'r Close`, whose frames (of `impl for &'x X`) register
// nothing. Without a binder this was already so.
macro_rules! binder_wrapper {
    ($name:ident [$($args:tt)*]) => {
        mod $name {
            use decycle::decycle;

            #[decycle]
            pub trait Tr<A> {
                fn f(&self, a: &A, d: u32) -> u32;
            }

            pub struct Open;
            impl Tr<u8> for Open {
                fn f(&self, _: &u8, _: u32) -> u32 {
                    10
                }
            }
            pub struct Close;
            impl Tr<u8> for Close {
                fn f(&self, _: &u8, _: u32) -> u32 {
                    20
                }
            }

            pub struct Group<T, O, C>(pub T, pub O, pub C);

            #[decycle($($args)*)]
            pub mod m {
                #[decycle]
                use super::Tr;
                use super::{Close, Group, Open};

                impl<'x, A, X: Tr<A>> Tr<A> for &'x X {
                    fn f(&self, a: &A, d: u32) -> u32 {
                        (**self).f(a, d)
                    }
                }

                impl<A, T: Tr<A>, O: Tr<A>, C: Tr<A>> Tr<A> for Group<T, O, C> {
                    fn f(&self, a: &A, d: u32) -> u32 {
                        self.0.f(a, d) + self.1.f(a, d) + self.2.f(a, d)
                    }
                }

                pub struct List;
                pub struct Item;

                impl<A> Tr<A> for List
                where
                    for<'r> Group<&'r Item, &'r Open, &'r Close>: Tr<A>,
                    Open: Tr<A>,
                    Close: Tr<A>,
                {
                    fn f(&self, a: &A, d: u32) -> u32 {
                        Group(&Item, &Open, &Close).f(a, d)
                    }
                }

                impl<A> Tr<A> for Item
                where
                    List: Tr<A>,
                {
                    fn f(&self, a: &A, d: u32) -> u32 {
                        if d == 0 {
                            1
                        } else {
                            List.f(a, d - 1) + 1
                        }
                    }
                }
            }

            #[test]
            fn runs_past_the_floor() {
                let n = std::thread::spawn(|| m::List.f(&0u8, 200)).join().unwrap();
                assert_eq!(n, 31 * 201);
                let n = std::thread::spawn(|| m::Item.f(&0u8, 200)).join().unwrap();
                assert_eq!(n, 31 * 200 + 1);
                assert_eq!(m::List.f(&0u8, 0), 31);
            }
        }
    };
}

binder_wrapper!(binder_wrapper []);
binder_wrapper!(binder_wrapper_level_1[recurse_level = 1]);
