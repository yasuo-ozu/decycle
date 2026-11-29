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
