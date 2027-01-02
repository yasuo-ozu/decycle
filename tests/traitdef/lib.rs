use std::fmt::Debug;
use std::hash::Hash;

// Local trait that exists only in this crate
#[decycle::announce::announce(announce = ::decycle::announce)]
pub trait LocalTrait {
    fn local_method(&self) -> usize;
}

pub trait TestTrait {
    fn test_method(&self) -> String;
}

pub trait CircularTrait {
    fn circular_method(&self) -> Box<dyn CircularTrait>;
}

pub trait ExtendedTrait {
    fn extended_method(&self) -> bool;
}

impl<T, const N: usize> LocalTrait for [T; N]
where
    T: Clone + Default,
{
    fn local_method(&self) -> usize {
        let _ = T::default();
        self.len()
    }
}

impl<T> LocalTrait for [T]
where
    T: PartialEq + Clone,
{
    fn local_method(&self) -> usize {
        if !self.is_empty() {
            let _ = self[0].clone();
        }
        self.len()
    }
}

impl<T, U> LocalTrait for (T, U)
where
    T: Clone + Send,
    U: Sync + Default,
{
    fn local_method(&self) -> usize {
        let _ = self.0.clone();
        let _ = U::default();
        2
    }
}

impl<T, U, V> LocalTrait for (T, U, V)
where
    T: Clone + Send,
    U: Sync,
    V: Default + Send,
{
    fn local_method(&self) -> usize {
        let _ = self.0.clone();
        let _ = V::default();
        3
    }
}

impl<T, U> TestTrait for (T, U)
where
    T: Clone + Send,
    U: Debug + Default,
{
    fn test_method(&self) -> String {
        let _cloned = self.0.clone();
        let default_u = U::default();
        format!("tuple(2): {:?}", default_u)
    }
}

impl<T, U, V> TestTrait for (T, U, V)
where
    T: Send + Sync,
    U: Clone,
    V: Debug + Hash,
{
    fn test_method(&self) -> String {
        let _ = self.1.clone();
        format!("tuple(3): {:?}", self.2)
    }
}

impl<T, const N: usize> CircularTrait for [T; N]
where
    T: Clone + Send + Sync + Default + 'static,
{
    fn circular_method(&self) -> Box<dyn CircularTrait> {
        Box::new((T::default(), 42u32))
    }
}

impl<T, U> CircularTrait for (T, U)
where
    T: Default + Clone + Send + Sync + 'static,
    U: Send + Sync,
{
    fn circular_method(&self) -> Box<dyn CircularTrait> {
        let default_t = T::default();
        Box::new((default_t.clone(), default_t))
    }
}

impl<T> ExtendedTrait for [T]
where
    T: PartialEq + Clone,
{
    fn extended_method(&self) -> bool {
        if self.len() >= 2 {
            self[0] == self[1]
        } else {
            !self.is_empty()
        }
    }
}

impl<T, U, V> ExtendedTrait for (T, U, V)
where
    T: Hash + Eq,
    U: Debug + Clone,
    V: Send + Sync,
{
    fn extended_method(&self) -> bool {
        let _ = self.1.clone();
        use std::collections::hash_map::DefaultHasher;
        use std::hash::Hasher;
        let mut hasher = DefaultHasher::new();
        self.0.hash(&mut hasher);
        hasher.finish().is_multiple_of(2)
    }
}

// A foreign `#[decycle]` trait whose default method body holds a `macro_rules!` using `$crate`,
// and one whose default body holds a `$(..)*` repetition.
pub fn dollar_crate_helper() -> usize {
    7
}

#[decycle::announce::announce(announce = ::decycle::announce)]
pub trait DollarCrateDefault {
    fn base(&self) -> usize;
    fn with_helper(&self) -> usize {
        macro_rules! helper {
            () => {
                $crate::dollar_crate_helper()
            };
        }
        self.base() + helper!()
    }
}

#[decycle::announce::announce(announce = ::decycle::announce)]
pub trait RepetitionDefault {
    fn base2(&self) -> usize;
    fn summed(&self) -> usize {
        macro_rules! sum {
            ($($x:expr),*) => { 0 $(+ $x)* };
        }
        sum!(self.base2(), 1, 2)
    }
}

// `mock = path`: a stand-in for a real trait that is not announced itself. Only the stand-in's
// trampoline is emitted, at the item's path (`traitdef::stand::Weigh!`). `#[decycle] use` sites
// treat its copy as `crate::real::Weigh`.
pub mod real {
    pub trait Weigh {
        fn weigh(&self, depth: usize) -> usize;
        fn doubled(&self) -> usize {
            self.weigh(0) * 2
        }
    }
}

pub mod stand {
    #[decycle::announce::announce(announce = ::decycle::announce, mock = crate::real::Weigh)]
    pub trait Weigh {
        fn weigh(&self, depth: usize) -> usize;
        fn doubled(&self) -> usize {
            self.weigh(0) * 2
        }
    }
}

// A stand-in named differently from its real trait: `#[decycle] use` it `as` the real name. Its
// copy names a type of this crate by its absolute path: announce type-checks the mock copy in a
// hidden module, and the path must resolve at every use site.
pub mod stand_renamed {
    #[decycle::announce::announce(announce = ::decycle::announce, mock = crate::real_unit::Measure)]
    pub trait MeasureStandIn {
        fn measure(&self, depth: usize) -> crate::tys::Unit;
    }
}

pub mod real_unit {
    pub trait Measure {
        fn measure(&self, depth: usize) -> crate::tys::Unit;
    }
}

// A type of this crate, named by its absolute path in the announced trait below.
pub mod tys {
    pub struct Unit(pub usize);
}

// Validated at its definition by `decycle::check`, and announced with a type of this crate.
pub mod checked {
    #[decycle::announce::announce(announce = ::decycle::announce, decycle::check)]
    pub trait FromTys {
        fn unit(&self, depth: usize) -> crate::tys::Unit;
    }
}

// For `#[decycle(flatten_bounds)]` modules in other crates: a trait with rules, and a module that
// announces a generic type with its impls.
pub mod flatten_bounds {
    // The rules name the trait by its absolute path, which other crates read as `$crate::..`.
    #[decycle::announce::announce(
        announce = ::decycle::announce,
        allow_std_prelude = true,
        meta = decycle::rules(
            (Vec<$t:ty>) => { $t: crate::flatten_bounds::Weight },
            (($a:ty, $b:ty)) => {
                $a: crate::flatten_bounds::Weight,
                $b: crate::flatten_bounds::Weight
            }
        )
    )]
    pub trait Weight {
        fn weight(&self) -> usize;
    }

    impl<T: Weight> Weight for Vec<T> {
        fn weight(&self) -> usize {
            self.iter().map(Weight::weight).sum()
        }
    }

    impl<A: Weight, B: Weight> Weight for (A, B) {
        fn weight(&self) -> usize {
            self.0.weight() + self.1.weight()
        }
    }

    impl Weight for u8 {
        fn weight(&self) -> usize {
            usize::from(*self)
        }
    }

    /// A trait of this crate that the rule of `Walk` needs. Another crate may have its own trait
    /// with this name.
    pub trait Tag {
        fn tag(&self) -> usize;
    }

    /// The wrapper that the rule of `Walk` is for.
    pub struct Wrap<T>(pub T);

    // The rule needs `crate::flatten_bounds::Tag`, which other crates read as `$crate::..`.
    #[decycle::announce::announce(
        announce = ::decycle::announce,
        meta = decycle::rules(
            (Wrap<$t:ty>) => { $t: crate::flatten_bounds::Walk + crate::flatten_bounds::Tag }
        )
    )]
    pub trait Walk {
        fn walk(&self) -> usize;
    }

    impl<T: Walk + Tag> Walk for Wrap<T> {
        fn walk(&self) -> usize {
            self.0.walk() + self.0.tag()
        }
    }

    // Announces `Labeled` with its impl, which names only its parameter and prelude types: the
    // modules using it follow `(u8, Vec<T>): Weight` through the rules of `Weight`.
    #[decycle::decycle(flatten_bounds, module = crate::flatten_bounds::boxes)]
    pub mod boxes {
        #[decycle]
        use crate::flatten_bounds::Weight;

        #[decycle::announce::announce(announce = ::decycle::announce)]
        pub struct Labeled<T>(pub (u8, ::std::vec::Vec<T>));

        impl<T> Weight for Labeled<T>
        where
            (u8, Vec<T>): Weight,
        {
            fn weight(&self) -> usize {
                self.0.weight()
            }
        }
    }
}
