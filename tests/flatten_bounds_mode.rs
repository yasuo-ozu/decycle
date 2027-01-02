//! `#[decycle(flatten_bounds)]`: the module's impls are solved by following each bound through the
//! impls of the module, the rules of the traits and the impls of announced types.

#[decycle::decycle(flatten_bounds)]
mod calculator {
    #[decycle]
    pub trait Evaluate {
        fn evaluate(&self, input: &[&'static str], index: &mut usize) -> i32;
    }

    pub struct Expr;
    pub struct Term;

    impl Evaluate for Expr
    where
        Term: Evaluate,
    {
        fn evaluate(&self, input: &[&'static str], index: &mut usize) -> i32 {
            let left = Term.evaluate(input, index);
            if *index >= input.len() {
                return left;
            }
            let op = input[*index];
            *index += 1;
            let right = Term.evaluate(input, index);
            match op {
                "+" => left + right,
                "-" => left - right,
                _ => left,
            }
        }
    }

    impl Evaluate for Term
    where
        Expr: Evaluate,
    {
        fn evaluate(&self, input: &[&'static str], index: &mut usize) -> i32 {
            let token = input[*index];
            *index += 1;
            if token == "(" {
                let result = Expr.evaluate(input, index);
                *index += 1;
                result
            } else {
                token.parse::<i32>().unwrap()
            }
        }
    }
}

#[test]
fn calculator() {
    use calculator::{Evaluate, Expr};
    let mut index = 0;
    assert_eq!(Expr.evaluate(&["2", "+", "3"], &mut index), 5);
    let mut index = 0;
    assert_eq!(
        Expr.evaluate(&["(", "4", "-", "1", ")", "+", "3"], &mut index),
        6
    );
}

// ----- wrappers, through the rules of a trait ----------------------------------------------------

/// `Vec<$t>`, `Box<$t>` and `Option<$t>` each need `$t: Size`, as their impls below say.
#[decycle::announce::announce(
    announce = ::decycle::announce,
    allow_std_prelude = true,
    meta = decycle::rules(
        (Vec<$t:ty>) => { $t: Size },
        (Box<$t:ty>) => { $t: Size },
        (Option<$t:ty>) => { $t: Size }
    )
)]
pub trait Size {
    fn size(&self) -> usize;
}

impl<T: Size> Size for Vec<T> {
    fn size(&self) -> usize {
        self.iter().map(Size::size).sum()
    }
}

impl<T: Size> Size for Box<T> {
    fn size(&self) -> usize {
        (**self).size()
    }
}

impl<T: Size> Size for Option<T> {
    fn size(&self) -> usize {
        self.as_ref().map_or(0, Size::size)
    }
}

#[decycle::decycle(flatten_bounds)]
mod wrappers {
    #[decycle]
    use super::Size;

    // The box is there to show a bound through two wrappers.
    #[allow(clippy::vec_box)]
    pub struct Block(pub Vec<Box<Stmt>>);
    pub enum Stmt {
        Expr(Expr),
        Block(Block),
    }
    pub struct Expr(pub Option<Box<Block>>);

    // `Vec<Box<Stmt>>: Size` needs `Box<Stmt>: Size` (rule of `Vec`), then `Stmt: Size` (rule of
    // `Box`), which is the impl below.
    impl Size for Block
    where
        Vec<Box<Stmt>>: Size,
    {
        fn size(&self) -> usize {
            1 + self.0.size()
        }
    }

    impl Size for Stmt
    where
        Expr: Size,
        Block: Size,
    {
        fn size(&self) -> usize {
            match self {
                Stmt::Expr(e) => e.size(),
                Stmt::Block(b) => b.size(),
            }
        }
    }

    impl Size for Expr
    where
        Option<Box<Block>>: Size,
    {
        fn size(&self) -> usize {
            1 + self.0.size()
        }
    }
}

#[test]
fn wrappers_through_rules() {
    use wrappers::{Block, Expr, Stmt};
    let inner = Block(vec![Box::new(Stmt::Expr(Expr(None)))]);
    let block = Block(vec![
        Box::new(Stmt::Expr(Expr(Some(Box::new(inner))))),
        Box::new(Stmt::Block(Block(Vec::new()))),
    ]);
    // Block(1) + [Expr(1) + Block(1) + [Expr(1)]] + [Block(1)]
    assert_eq!(block.size(), 5);
}

// ----- a generic type announced in one module, used in the cycle of another ----------------------

#[decycle::decycle]
pub trait ProcessData {
    fn process(&self) -> ::std::string::String;
}

impl ProcessData for String {
    fn process(&self) -> String {
        format!("String: {}", self)
    }
}

#[decycle::decycle(flatten_bounds)]
pub mod data_types {
    #[decycle]
    use super::ProcessData;

    // Announced: its announcement carries its impl, `T: ProcessData`.
    #[decycle::announce::announce(announce = ::decycle::announce)]
    pub struct DataStruct<T> {
        pub value: ::std::string::String,
        pub phantom: ::core::marker::PhantomData<T>,
    }

    impl<T> ProcessData for DataStruct<T>
    where
        T: ProcessData,
    {
        fn process(&self) -> String {
            format!("DataStruct({})", self.value)
        }
    }
}

#[decycle::decycle(flatten_bounds)]
pub mod circular_impls {
    use std::marker::PhantomData;

    #[decycle]
    use super::ProcessData;
    // Brings in the impls that the announcement of `DataStruct` carries.
    #[decycle]
    use super::data_types::DataStruct;

    pub struct CyclicA<T> {
        pub data: DataStruct<T>,
    }

    pub struct CyclicB<T> {
        pub value: String,
        pub phantom: PhantomData<T>,
    }

    // The cycle is in the parameter of `DataStruct`: `DataStruct<CyclicB<T>>` needs
    // `CyclicB<T>: ProcessData`, which needs `DataStruct<CyclicA<T>>: ProcessData`, and so on.
    impl<T> ProcessData for CyclicA<T>
    where
        T: Clone,
        DataStruct<CyclicB<T>>: ProcessData,
    {
        fn process(&self) -> String {
            format!("CyclicA with DataStruct: {}", self.data.value)
        }
    }

    impl<T> ProcessData for CyclicB<T>
    where
        T: Clone,
        DataStruct<CyclicA<T>>: ProcessData,
    {
        fn process(&self) -> String {
            let inner: DataStruct<CyclicA<T>> = DataStruct {
                value: self.value.clone(),
                phantom: PhantomData,
            };
            format!("CyclicB: {}", inner.process())
        }
    }
}

#[test]
fn announced_generic_type() {
    use data_types::DataStruct;
    use std::marker::PhantomData;
    let data = DataStruct::<String> {
        value: "hello".to_string(),
        phantom: PhantomData,
    };
    assert_eq!(data.process(), "DataStruct(hello)");
    let a = circular_impls::CyclicA {
        data: DataStruct::<String> {
            value: "cyclic".to_string(),
            phantom: PhantomData,
        },
    };
    assert_eq!(a.process(), "CyclicA with DataStruct: cyclic");
    let b = circular_impls::CyclicB::<String> {
        value: "test".to_string(),
        phantom: PhantomData,
    };
    assert_eq!(b.process(), "CyclicB: DataStruct(test)");
}

// ----- cross-trait cycles ------------------------------------------------------------------------

#[decycle::decycle(flatten_bounds)]
mod cross {
    #[decycle]
    pub trait Even {
        fn even(&self, n: u32) -> bool;
    }
    #[decycle]
    pub trait Odd {
        fn odd(&self, n: u32) -> bool;
    }

    pub struct E;
    pub struct O;

    impl Even for E
    where
        O: Odd,
    {
        fn even(&self, n: u32) -> bool {
            n == 0 || O.odd(n - 1)
        }
    }

    impl Odd for O
    where
        E: Even,
    {
        fn odd(&self, n: u32) -> bool {
            n != 0 && E.even(n - 1)
        }
    }
}

#[test]
fn cross_trait_cycle() {
    use cross::{Even, Odd, E, O};
    assert!(E.even(10));
    assert!(!E.even(7));
    assert!(O.odd(7));
}

// ----- a bound that nothing matches is a leaf ----------------------------------------------------

#[decycle::decycle]
pub trait Describe {
    fn describe(&self) -> ::std::string::String;
}

impl Describe for String {
    fn describe(&self) -> String {
        self.clone()
    }
}

#[decycle::decycle(flatten_bounds)]
mod leaf {
    #[decycle]
    use super::Describe;

    pub struct Node(pub Option<Box<Leaf>>, pub String);
    pub struct Leaf(pub Node);

    // No impl of the module, rule or announced type matches `String: Describe`: it stays as
    // written, and rustc proves it with the impl above.
    impl Describe for Node
    where
        Leaf: Describe,
        String: Describe,
    {
        fn describe(&self) -> String {
            match &self.0 {
                Some(leaf) => format!("{}({})", self.1.describe(), leaf.describe()),
                None => self.1.describe(),
            }
        }
    }

    impl Describe for Leaf
    where
        Node: Describe,
    {
        fn describe(&self) -> String {
            self.0.describe()
        }
    }
}

#[test]
fn unmatched_bound_is_left_to_rustc() {
    use leaf::{Leaf, Node};
    let node = Node(
        Some(Box::new(Leaf(Node(None, "inner".to_string())))),
        "outer".to_string(),
    );
    assert_eq!(node.describe(), "outer(inner)");
}

// ----- `module = path`: announced impls that name other types of their module ---------------------

#[decycle::decycle(flatten_bounds, module = crate::shapes)]
pub mod shapes {
    #[decycle]
    use super::Size;

    // Announced as `::core::option::Option<::std::boxed::Box<crate::shapes::Pair<T>>>`.
    #[decycle::announce::announce(announce = ::decycle::announce)]
    pub struct Pair<T>(pub T, pub Holder<T>);

    #[decycle::announce::announce(announce = ::decycle::announce)]
    pub struct Holder<T>(pub ::core::option::Option<::std::boxed::Box<T>>);

    // Announced as `crate::shapes::Holder<T>: Size`, which the modules using `Pair` follow through
    // the announcement of `Holder`.
    impl<T> Size for Pair<T>
    where
        T: Size,
        Holder<T>: Size,
    {
        fn size(&self) -> usize {
            self.0.size() + self.1.size()
        }
    }

    impl<T> Size for Holder<T>
    where
        Option<Box<T>>: Size,
    {
        fn size(&self) -> usize {
            1 + self.0.size()
        }
    }
}

#[decycle::decycle(flatten_bounds)]
mod uses_shapes {
    #[decycle]
    use super::shapes::{Holder, Pair};
    #[decycle]
    use super::Size;

    pub struct Node(pub Option<Box<Pair<Node>>>);

    impl Size for Node
    where
        Option<Box<Pair<Node>>>: Size,
    {
        fn size(&self) -> usize {
            1 + self.0.size()
        }
    }
}

#[test]
fn module_path_announced_types() {
    use shapes::{Holder, Pair};
    use uses_shapes::Node;
    let leaf = Node(None);
    let node = Node(Some(Box::new(Pair(
        leaf,
        Holder(Some(Box::new(Node(None)))),
    ))));
    // Node(1) + [Node(1) + Holder(1) + [Node(1)]]
    assert_eq!(node.size(), 4);
}

// ----- the generic parameters of a trait in its rules ----------------------------------------------

// The rules name `S`, the parameter of the trait: `X: TraitA<u8>` matches with `S = u8`.
#[decycle::announce::announce(
    announce = ::decycle::announce,
    allow_std_prelude = true,
    meta = decycle::rules((($t1:ty, $t2:ty)) => { $t1: TraitA<S>, $t2: TraitB<S>, S: ::core::fmt::Display + Default })
)]
pub trait TraitA<S> {
    fn get_a(&self) -> String;
}

impl<T1, T2, S> TraitA<S> for (T1, T2)
where
    T1: TraitA<S>,
    T2: TraitB<S>,
    S: std::fmt::Display + Default,
{
    fn get_a(&self) -> String {
        format!(
            "A:{} ({}, {})",
            S::default(),
            self.0.get_a(),
            self.1.get_b()
        )
    }
}

#[decycle::announce::announce(
    announce = ::decycle::announce,
    allow_std_prelude = true,
    meta = decycle::rules((($t1:ty, $t2:ty)) => { $t1: TraitB<S>, $t2: TraitA<S>, S: ::core::fmt::Display + Default })
)]
pub trait TraitB<S> {
    fn get_b(&self) -> String;
}

impl<T1, T2, S> TraitB<S> for (T1, T2)
where
    T1: TraitB<S>,
    T2: TraitA<S>,
    S: std::fmt::Display + Default,
{
    fn get_b(&self) -> String {
        format!(
            "B:{} ({}, {})",
            S::default(),
            self.0.get_b(),
            self.1.get_a()
        )
    }
}

#[decycle::decycle(flatten_bounds)]
mod trait_generics {
    #[decycle]
    use super::{TraitA, TraitB};
    use std::fmt::UpperHex;

    pub struct TypeA<U>(pub U);
    pub struct TypeB<U>(pub U);
    pub struct Cyclic<U>(pub U);

    impl<Q, U: UpperHex> TraitA<Q> for TypeA<U> {
        fn get_a(&self) -> String {
            format!("A {:X}", self.0)
        }
    }

    impl<Q, U: UpperHex> TraitB<Q> for TypeB<U> {
        fn get_b(&self) -> String {
            format!("B {:X}", self.0)
        }
    }

    // `Cyclic<U>: TraitA<S>` needs `(TypeA<U>, (TypeB<U>, Cyclic<U>)): TraitA<S>`, which comes back
    // to it through the rules of both traits, with `S` as the bound gives it.
    impl<S, U> TraitA<S> for Cyclic<U>
    where
        U: UpperHex + Copy,
        (TypeA<U>, (TypeB<U>, Cyclic<U>)): TraitA<S>,
    {
        fn get_a(&self) -> String {
            format!("Cyclic {:X}", self.0)
        }
    }

    impl<S, U> TraitB<S> for Cyclic<U>
    where
        U: UpperHex + Copy,
        (Cyclic<U>, TypeB<U>): TraitA<S>,
    {
        fn get_b(&self) -> String {
            let inner: (Cyclic<U>, TypeB<U>) = (Cyclic(self.0), TypeB(self.0));
            format!("CyclicB [{}]", TraitA::<S>::get_a(&inner))
        }
    }
}

#[test]
fn rules_with_trait_parameters() {
    use trait_generics::{Cyclic, TypeA};
    assert_eq!(TraitA::<u8>::get_a(&Cyclic(255u8)), "Cyclic FF");
    assert_eq!(
        TraitB::<u8>::get_b(&Cyclic(10u8)),
        "CyclicB [A:0 (Cyclic A, B A)]"
    );
    let pair = (TypeA(1u8), (trait_generics::TypeB(2u8), Cyclic(3u8)));
    assert_eq!(
        TraitA::<i32>::get_a(&pair),
        "A:0 (A 1, B:0 (B 2, Cyclic 3))"
    );
}

// ----- lifetime bounds in rules ----------------------------------------------------------------

#[decycle::announce::announce(
    announce = ::decycle::announce,
    meta = decycle::rules((($a:ty, $b:ty)) => { $a: crate::Count + 'static, $b: crate::Count })
)]
pub trait Count {
    fn count(&self) -> usize;
}

impl<A: Count + 'static, B: Count> Count for (A, B) {
    fn count(&self) -> usize {
        self.0.count() + self.1.count()
    }
}

impl Count for u8 {
    fn count(&self) -> usize {
        1
    }
}

#[decycle::decycle(flatten_bounds)]
mod lifetimes {
    #[decycle]
    use super::Count;

    pub struct Wrap<T>(pub Option<Box<(T, Wrap<T>)>>);

    // `Wrap<T>` -> `(T, Wrap<T>)` -> `Wrap<T>`: the cycle is flattened away, and the impl keeps
    // `T: 'static` from the rule, which the tuple's impl needs.
    impl<T> Count for Wrap<T>
    where
        (T, Self): Count,
    {
        fn count(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |pair| pair.count())
        }
    }
}

#[test]
fn rule_lifetime_bounds() {
    use lifetimes::Wrap;
    let w = Wrap(Some(Box::new((
        7u8,
        Wrap(Some(Box::new((8u8, Wrap(None))))),
    ))));
    // Wrap(1) + u8(1) + Wrap(1) + u8(1) + Wrap(1)
    assert_eq!(w.count(), 5);
}

// ----- a self-loop, and a blanket impl of the module ---------------------------------------------

#[decycle::decycle(flatten_bounds)]
mod self_loop {
    #[decycle]
    pub trait Depth {
        fn depth(&self) -> usize;
    }

    pub struct Wrap<T>(pub T);
    pub struct List(pub Option<Box<Wrap<List>>>);

    // A blanket impl of the module, with its bound on the parameter.
    impl<T: Depth> Depth for Wrap<T> {
        fn depth(&self) -> usize {
            self.0.depth()
        }
    }

    // `List: Depth` needs `Wrap<List>: Depth` (the impl above), which needs `List: Depth`.
    impl Depth for List
    where
        Wrap<List>: Depth,
        Self: Depth,
    {
        fn depth(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |w| w.depth())
        }
    }
}

#[test]
fn self_loop_and_blanket_impl() {
    use self_loop::{Depth, List, Wrap};
    let list = List(Some(Box::new(Wrap(List(Some(Box::new(Wrap(List(None)))))))));
    assert_eq!(list.depth(), 3);
}

// ----- impls under `#[cfg]` ---------------------------------------------------------------------

pub trait Never {}

#[decycle::decycle(flatten_bounds)]
pub mod cfg_wrappers {
    #[decycle]
    use super::Count;

    #[decycle::announce::announce(announce = ::decycle::announce)]
    pub struct Boxed<T>(pub ::core::option::Option<::std::boxed::Box<T>>);

    // Removed by its `cfg`: it neither proves a bound nor is announced, so the modules using
    // `Boxed` do not get `T: Never`.
    #[cfg(any())]
    impl<T> Count for Boxed<T>
    where
        T: Count + super::Never,
    {
        fn count(&self) -> usize {
            0
        }
    }

    #[cfg(not(any()))]
    impl<T> Count for Boxed<T>
    where
        T: Count,
    {
        fn count(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |t| t.count())
        }
    }
}

#[decycle::decycle(flatten_bounds)]
mod cfg_user {
    #[decycle]
    use super::cfg_wrappers::Boxed;
    #[decycle]
    use super::Count;

    pub struct Node(pub Boxed<Node>);

    impl Count for Node
    where
        Boxed<Node>: Count,
    {
        fn count(&self) -> usize {
            1 + self.0.count()
        }
    }
}

#[test]
fn cfg_impls() {
    use cfg_user::Node;
    use cfg_wrappers::Boxed;
    let node = Node(Boxed(Some(Box::new(Node(Boxed(None))))));
    // Node(1) + Boxed(1) + Node(1) + Boxed(1)
    assert_eq!(node.count(), 4);
}

// `cfg` inside `cfg_attr` is evaluated too.
#[decycle::decycle(flatten_bounds)]
mod cfg_attr_impls {
    #[decycle]
    use super::Count;

    pub struct Boxed<T>(pub Option<Box<T>>);
    pub struct Node(pub Boxed<Node>);

    // Removed: it neither proves a bound nor gives `Node` the bound `Never`.
    #[cfg_attr(all(), cfg(any()))]
    impl<T> Count for Boxed<T>
    where
        T: Count + super::Never,
    {
        fn count(&self) -> usize {
            0
        }
    }

    #[cfg_attr(all(), cfg(all()), allow(clippy::needless_lifetimes))]
    impl<T> Count for Boxed<T>
    where
        T: Count,
    {
        fn count(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |t| t.count())
        }
    }

    impl Count for Node
    where
        Boxed<Node>: Count,
    {
        fn count(&self) -> usize {
            1 + self.0.count()
        }
    }
}

#[test]
fn cfg_attr_impls() {
    use cfg_attr_impls::{Boxed, Node};
    let node = Node(Boxed(Some(Box::new(Node(Boxed(None))))));
    // Node(1) + Boxed(1) + Node(1) + Boxed(1)
    assert_eq!(node.count(), 4);
}

// A conditional impl keeps its place: a bound is followed through the first impl that matches it in
// the order of the source.
#[decycle::decycle(flatten_bounds)]
mod cfg_order {
    #[decycle]
    pub trait Tr {
        fn f(&self) -> usize;
    }

    pub trait Marker {}

    pub struct Wrap(pub Option<Box<Node>>);
    pub struct Node(pub Wrap);

    // First in the source, so `Wrap: Tr` is followed through it.
    #[cfg(not(any()))]
    impl Tr for Wrap
    where
        Node: Tr,
    {
        fn f(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |n| n.f())
        }
    }

    // `Wrap` is not `Marker`, but the head matches `Wrap: Tr` as written.
    impl<T: Marker> Tr for T {
        fn f(&self) -> usize {
            100
        }
    }

    impl Tr for Node
    where
        Wrap: Tr,
    {
        fn f(&self) -> usize {
            1 + self.0.f()
        }
    }
}

#[test]
fn cfg_impl_keeps_its_place() {
    use cfg_order::{Node, Tr, Wrap};
    let node = Node(Wrap(Some(Box::new(Node(Wrap(None))))));
    // Node(1) + Wrap(1) + Node(1) + Wrap(1)
    assert_eq!(node.f(), 4);
}

// ----- const arguments, and a bound on an associated type -----------------------------------------

pub trait Elem {
    type E;
}

#[decycle::decycle(flatten_bounds)]
pub mod arrays {
    #[decycle]
    use super::Count;

    #[decycle::announce::announce(announce = ::decycle::announce)]
    pub struct Arr<T, const N: usize>(pub [::core::option::Option<::std::boxed::Box<T>>; N]);

    impl<T, const N: usize> Count for Arr<T, N>
    where
        T: Count,
    {
        fn count(&self) -> usize {
            self.0.iter().flatten().map(|t| t.count()).sum::<usize>() + N
        }
    }
}

#[decycle::decycle(flatten_bounds)]
mod tree {
    #[decycle]
    use super::arrays::Arr;
    #[decycle]
    use super::Count;

    // A bound on an associated type whose trait it names: on the cycle, it is carried as
    // `<Leaf as crate::Elem>::E: Count`, which rustc proves (`u8: Count`). `T::E: Count` could not
    // be written once `T` is `Leaf`, and is an error.
    pub struct Local<T>(pub Option<Box<T>>);

    impl<T> Count for Local<T>
    where
        T: Count + crate::Elem,
        <T as crate::Elem>::E: Count,
    {
        fn count(&self) -> usize {
            self.0.as_ref().map_or(0, |t| t.count()) + 2
        }
    }

    pub struct Node(pub Arr<Leaf, 2>);
    pub struct Leaf(pub Option<Box<Node>>);
    pub struct Other(pub Local<Leaf>);

    impl crate::Elem for Leaf {
        type E = u8;
    }

    impl Count for Node
    where
        Arr<Leaf, 2>: Count,
    {
        fn count(&self) -> usize {
            self.0.count() + 1
        }
    }

    impl Count for Leaf
    where
        Node: Count,
        Other: Count,
    {
        fn count(&self) -> usize {
            self.0.as_ref().map_or(0, |n| n.count()) + 1
        }
    }

    impl Count for Other
    where
        Local<Leaf>: Count,
    {
        fn count(&self) -> usize {
            self.0.count()
        }
    }
}

#[test]
fn const_arguments_and_projections() {
    use arrays::Arr;
    use tree::{Leaf, Local, Node, Other};
    let node = Node(Arr([Some(Box::new(Leaf(None))), None]));
    // Arr: Leaf(1) + 2, Node: + 1
    assert_eq!(node.count(), 4);
    let other = Other(Local(Some(Box::new(Leaf(None)))));
    assert_eq!(other.count(), 3);
}

// ----- a trait with rules and an announced type of another crate ---------------------------------

#[decycle::decycle(flatten_bounds)]
mod across_crates {
    #[decycle]
    use traitdef::flatten_bounds::{boxes::Labeled, Weight};

    pub struct Node(pub Labeled<Node>);

    // `Labeled<Node>: Weight` needs `(u8, Vec<Node>): Weight` (the impl that `Labeled` announces),
    // then `u8: Weight` and `Vec<Node>: Weight` (the rule of tuples), then `Node: Weight` (the
    // rule of `Vec`).
    impl Weight for Node
    where
        Labeled<Node>: Weight,
    {
        fn weight(&self) -> usize {
            1 + self.0.weight()
        }
    }
}

#[test]
fn across_crates() {
    use across_crates::Node;
    use traitdef::flatten_bounds::{boxes::Labeled, Weight};
    let leaf = Node(Labeled((2, Vec::new())));
    let node = Node(Labeled((3, vec![leaf, Node(Labeled((4, Vec::new())))])));
    // Node(1) + 3 + [Node(1) + 2] + [Node(1) + 4]
    assert_eq!(node.weight(), 12);
}

// ----- a trait of another crate, and one of this crate, with one name ---------------------------

/// A trait of this crate with the path of the one that the rule of `Walk` needs, but for its crate:
/// `crate::flatten_bounds::Tag`, where the rule says `$crate::flatten_bounds::Tag`.
pub mod flatten_bounds {
    pub trait Tag {
        fn tag(&self) -> usize;
    }
}

#[decycle::decycle(flatten_bounds)]
mod two_tags {
    #[decycle]
    use traitdef::flatten_bounds::Walk;
    use traitdef::flatten_bounds::Wrap;

    pub struct A<T>(pub T, pub Option<Box<Wrap<B<T>>>>);
    pub struct B<T>(pub T, pub Option<Box<Wrap<A<T>>>>);

    impl<T: Copy + Into<usize>> traitdef::flatten_bounds::Tag for A<T> {
        fn tag(&self) -> usize {
            self.0.into() * 10
        }
    }

    impl<T: Copy + Into<usize>> traitdef::flatten_bounds::Tag for B<T> {
        fn tag(&self) -> usize {
            self.0.into() * 100
        }
    }

    impl<T> crate::flatten_bounds::Tag for A<T> {
        fn tag(&self) -> usize {
            1000
        }
    }

    impl<T> Walk for A<T>
    where
        Wrap<B<T>>: Walk,
    {
        fn walk(&self) -> usize {
            1 + self.1.as_ref().map_or(0, |w| w.walk())
        }
    }

    // The cycle needs `A<T>: $crate::flatten_bounds::Tag` (the rule of `Wrap`, read from
    // `traitdef`) and `A<T>: crate::flatten_bounds::Tag` (this impl): two bounds, both kept.
    impl<T> Walk for B<T>
    where
        Wrap<A<T>>: Walk,
        A<T>: crate::flatten_bounds::Tag,
    {
        fn walk(&self) -> usize {
            1 + self
                .1
                .as_ref()
                .map_or(0, |w| w.walk() + crate::flatten_bounds::Tag::tag(&w.0))
        }
    }
}

#[test]
fn a_foreign_and_a_local_trait_with_one_name() {
    use traitdef::flatten_bounds::{Walk, Wrap};
    use two_tags::{A, B};
    let b = B(2u8, Some(Box::new(Wrap(A(3u8, None)))));
    // B(1) + [A(1) + A's traitdef tag (30)] + A's crate tag (1000)
    assert_eq!(b.walk(), 1032);
}

// ----- a rule that names a trait of the module by its absolute path ------------------------------

// The rule of `Measure` names `Weight` of `traitdef` by its absolute path.
#[decycle::announce::announce(
    announce = ::decycle::announce,
    meta = decycle::rules((Pair<$t:ty>) => { $t: ::traitdef::flatten_bounds::Weight })
)]
pub trait Measure {
    fn measure(&self) -> usize;
}

pub struct Pair<T>(pub Option<Box<T>>);

impl<T: traitdef::flatten_bounds::Weight> Measure for Pair<T> {
    fn measure(&self) -> usize {
        self.0.as_ref().map_or(0, |t| t.weight())
    }
}

#[decycle::decycle(flatten_bounds)]
mod absolute_rule_path {
    #[decycle]
    use super::Measure;
    use super::Pair;
    #[decycle]
    use traitdef::flatten_bounds::Weight;

    pub struct Node(pub Pair<Node>);

    // `Pair<Node>: Measure` -> `Node: ::traitdef::flatten_bounds::Weight` (the rule), which is
    // `Weight`: a cycle.
    impl Weight for Node
    where
        Pair<Node>: Measure,
    {
        fn weight(&self) -> usize {
            1 + self.0.measure()
        }
    }
}

#[test]
fn rule_names_a_trait_by_its_absolute_path() {
    use absolute_rule_path::Node;
    use traitdef::flatten_bounds::Weight;
    let node = Node(Pair(Some(Box::new(Node(Pair(None))))));
    assert_eq!(node.weight(), 2);
}

// ----- the items of the impls are left as written ------------------------------------------------

// `async fn` and return-position `impl Trait`, which the other engines reject, are fine: only the
// `where` clauses change.
#[decycle::decycle(flatten_bounds)]
mod items_as_written {
    #[decycle]
    pub trait Walk {
        fn depth(&self) -> u32;
        fn values(&self) -> impl Iterator<Item = u32>;
        #[allow(async_fn_in_trait)]
        async fn total(&self) -> u32;
    }

    pub struct A(pub Option<Box<B>>);
    pub struct B(pub u32, pub Option<Box<A>>);

    impl Walk for A
    where
        B: Walk,
    {
        fn depth(&self) -> u32 {
            1 + self.0.as_ref().map_or(0, |b| b.depth())
        }
        fn values(&self) -> impl Iterator<Item = u32> {
            self.0.iter().map(|b| b.0)
        }
        async fn total(&self) -> u32 {
            self.0.as_ref().map_or(0, |b| b.0)
        }
    }

    impl Walk for B
    where
        A: Walk,
    {
        fn depth(&self) -> u32 {
            1 + self.1.as_ref().map_or(0, |a| a.depth())
        }
        fn values(&self) -> impl Iterator<Item = u32> {
            std::iter::once(self.0)
        }
        async fn total(&self) -> u32 {
            self.0
        }
    }
}

#[test]
fn items_as_written() {
    use items_as_written::{Walk, A, B};
    let a = A(Some(Box::new(B(5, Some(Box::new(A(None)))))));
    assert_eq!(a.depth(), 3);
    assert_eq!(a.values().collect::<Vec<_>>(), vec![5]);
    // The future is only built: proving `A: Walk` is what this checks.
    let _future = a.total();
}

// ----- `?Sized`, in impls, rules and announced impls ---------------------------------------------

#[decycle::announce::announce(
    announce = ::decycle::announce,
    meta = decycle::rules((($a:ty,)) => { $a: ?Sized + crate::Unsized })
)]
pub trait Unsized {
    fn unsized_count(&self) -> usize;
}

impl<A: ?Sized + Unsized> Unsized for (A,) {
    fn unsized_count(&self) -> usize {
        self.0.unsized_count()
    }
}

impl Unsized for str {
    fn unsized_count(&self) -> usize {
        self.len()
    }
}

#[decycle::decycle(flatten_bounds, module = crate::sized_wrappers)]
pub mod sized_wrappers {
    #[decycle]
    use super::Unsized;

    // `?Sized` inline, kept, and no part of the solving.
    #[decycle::announce::announce(announce = ::decycle::announce)]
    pub struct Wrap<T: ?Sized>(pub ::core::option::Option<::std::boxed::Box<T>>);

    impl<T: ?Sized + Unsized> Unsized for Wrap<T> {
        fn unsized_count(&self) -> usize {
            self.0.as_ref().map_or(0, |t| t.unsized_count()) + 1
        }
    }

    // `?Sized` in the `where` clause.
    #[decycle::announce::announce(announce = ::decycle::announce)]
    pub struct Pair<T: ?Sized>(pub ::core::option::Option<::std::boxed::Box<T>>);

    impl<T> Unsized for Pair<T>
    where
        T: ?Sized + Unsized,
    {
        fn unsized_count(&self) -> usize {
            self.0.as_ref().map_or(0, |t| t.unsized_count()) + 2
        }
    }
}

#[decycle::decycle(flatten_bounds)]
mod sized_user {
    #[decycle]
    use super::sized_wrappers::{Pair, Wrap};
    #[decycle]
    use super::Unsized;

    // A -> Wrap<B> -> B -> (Pair<A>,) -> Pair<A> -> A
    pub struct A(pub Wrap<B>);
    pub struct B(pub Option<Box<(Pair<A>,)>>);

    impl Unsized for A
    where
        Wrap<B>: Unsized,
    {
        fn unsized_count(&self) -> usize {
            self.0.unsized_count() + 100
        }
    }

    impl Unsized for B
    where
        (Pair<A>,): Unsized,
    {
        fn unsized_count(&self) -> usize {
            self.0.as_ref().map_or(0, |p| p.unsized_count()) + 1000
        }
    }
}

#[test]
fn maybe_sized() {
    use sized_user::{A, B};
    use sized_wrappers::{Pair, Wrap};
    let s: Wrap<str> = Wrap(Some("abc".into()));
    assert_eq!(s.unsized_count(), 4);
    let b = B(Some(Box::new((Pair(Some(Box::new(A(Wrap(None))))),))));
    assert_eq!(b.unsized_count(), 1 + 100 + 2 + 1000);
}

// ----- the implicit `T: Sized` of an impl on a cycle ---------------------------------------------

#[decycle::decycle(flatten_bounds)]
pub mod implicit_sized {
    #[decycle]
    pub trait Marker {
        fn mark() -> &'static str;
    }

    pub struct A<T: ?Sized>(pub Box<T>);
    pub struct B<T: ?Sized>(pub Box<T>);

    // `A<T>: Marker` needs `B<T>: Marker`, whose impl needs `T: Sized` (implicitly) and
    // `Vec<T>: Clone`. Both are carried here, where `T` is `?Sized`: `Vec<T>` alone would not be
    // well-formed.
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
        Vec<T>: Clone,
    {
        fn mark() -> &'static str {
            "B"
        }
    }
}

#[test]
fn implicit_sized_is_carried() {
    use implicit_sized::{Marker, A, B};
    assert_eq!(<B<u8> as Marker>::mark(), "B");
    assert_eq!(<A<u8> as Marker>::mark(), "A");
}

// ----- many bounds through the rules ---------------------------------------------------------------

#[decycle::announce::announce(
    announce = ::decycle::announce,
    meta = decycle::rules((($t:ty, $u:ty)) => { $t: crate::Deep, $u: crate::Deep }, (u8) => {})
)]
pub trait Deep {
    fn deep(&self) -> usize;
}

impl Deep for u8 {
    fn deep(&self) -> usize {
        1
    }
}

impl<T: Deep, U: Deep> Deep for (T, U) {
    fn deep(&self) -> usize {
        self.0.deep() + self.1.deep()
    }
}

#[decycle::decycle(flatten_bounds)]
mod chain {
    #[decycle]
    use super::Deep;

    pub struct A;

    // 24 bounds, each through the rules of `Deep` back to `A: Deep`.
    impl Deep for A
    where
        (u8, A): Deep,
        (u8, (u8, A)): Deep,
        (u8, (u8, (u8, A))): Deep,
        (u8, (u8, (u8, (u8, A)))): Deep,
        (u8, (u8, (u8, (u8, (u8, A))))): Deep,
        (u8, (u8, (u8, (u8, (u8, (u8, A)))))): Deep,
        (u8, (u8, (u8, (u8, (u8, (u8, (u8, A))))))): Deep,
        (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, A)))))))): Deep,
        (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, A))))))))): Deep,
        (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, A)))))))))): Deep,
        (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, A))))))))))): Deep,
        (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, A)))))))))))): Deep,
        (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, A))))))))))))): Deep,
        (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, A)))))))))))))): Deep,
        (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, A))))))))))))))): Deep,
        (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, A)))))))))))))))): Deep,
        (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, A))))))))))))))))): Deep,
        (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, A)))))))))))))))))): Deep,
        (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, A))))))))))))))))))): Deep,
        (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, A)))))))))))))))))))): Deep,
        (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, A))))))))))))))))))))): Deep,
        (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, A)))))))))))))))))))))): Deep,
        (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, A))))))))))))))))))))))): Deep,
        (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, (u8, A)))))))))))))))))))))))): Deep,
    {
        fn deep(&self) -> usize {
            1
        }
    }
}

#[test]
fn chain_depth() {
    assert_eq!(chain::A.deep(), 1);
    assert_eq!((0u8, (1u8, chain::A)).deep(), 3);
}

// ----- a trait renamed by its `use` ---------------------------------------------------------------

#[decycle::decycle(flatten_bounds)]
mod renamed {
    // The rules of `Size` name it `Size`; this module names it `Measure`.
    #[decycle]
    use super::Size as Measure;

    #[allow(clippy::vec_box)]
    pub struct Tree(pub Vec<Box<Tree>>);

    impl Measure for Tree
    where
        Vec<Box<Tree>>: Measure,
    {
        fn size(&self) -> usize {
            1 + self.0.size()
        }
    }
}

#[test]
fn renamed_trait() {
    use renamed::Tree;
    let tree = Tree(vec![Box::new(Tree(Vec::new())), Box::new(Tree(Vec::new()))]);
    assert_eq!(tree.size(), 3);
}

// ----- a trait renamed by the module that announces a type ---------------------------------------

#[decycle::decycle(flatten_bounds)]
pub mod renamed_announcer {
    // The impls of `Data` are announced with the trait's own name, `Count`, which the modules
    // reading them know.
    #[decycle]
    use super::Count as Cnt;

    #[decycle::announce::announce(announce = ::decycle::announce)]
    pub struct Data<T>(pub ::core::option::Option<::std::boxed::Box<T>>);

    impl<T> Cnt for Data<T>
    where
        T: Cnt,
    {
        fn count(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |t| t.count())
        }
    }
}

#[decycle::decycle(flatten_bounds)]
mod renamed_announcer_user {
    #[decycle]
    use super::renamed_announcer::Data;
    #[decycle]
    use super::Count;

    pub struct Node(pub Data<Node>);

    impl Count for Node
    where
        Data<Node>: Count,
    {
        fn count(&self) -> usize {
            1 + self.0.count()
        }
    }
}

#[test]
fn announcer_renames_the_trait() {
    use renamed_announcer::Data;
    use renamed_announcer_user::Node;
    let node = Node(Data(Some(Box::new(Node(Data(None))))));
    // Node(1) + Data(1) + Node(1) + Data(1)
    assert_eq!(node.count(), 4);
}

// ----- `Self` in the bounds of an announced impl -------------------------------------------------

#[decycle::decycle(flatten_bounds)]
pub mod self_announcer {
    #[decycle]
    use super::Size;

    #[derive(Clone)]
    #[decycle::announce::announce(announce = ::decycle::announce)]
    pub struct Data<T>(pub ::std::vec::Vec<T>);

    // `Self` is announced as it is: the module reading the impl puts in the type as its bound
    // names it.
    impl<T> Size for Data<T>
    where
        Self: Clone,
        Vec<T>: Size,
    {
        fn size(&self) -> usize {
            1 + self.0.size()
        }
    }
}

#[decycle::decycle(flatten_bounds)]
mod self_announcer_user {
    #[decycle]
    use super::self_announcer::Data;
    #[decycle]
    use super::Size;

    #[derive(Clone)]
    pub struct Node(pub Data<Node>);

    impl Size for Node
    where
        Data<Node>: Size,
    {
        fn size(&self) -> usize {
            1 + self.0.size()
        }
    }
}

#[test]
fn self_in_announced_impl() {
    use self_announcer::Data;
    use self_announcer_user::Node;
    let node = Node(Data(vec![Node(Data(vec![]))]));
    // Node(1) + Data(1) + Node(1) + Data(1)
    assert_eq!(node.size(), 4);
}

// ----- a self type with an elided lifetime ---------------------------------------------------------

#[decycle::decycle(flatten_bounds)]
mod elided {
    #[decycle]
    pub trait Look {
        fn look(&self) -> usize;
    }

    pub struct Foo(pub Option<Box<Bar>>);
    pub struct Bar(pub Option<&'static Foo>);

    // `&Foo` has an elided lifetime, which `&'static Foo: Look` below gives a value.
    impl Look for &Foo
    where
        Bar: Look,
    {
        fn look(&self) -> usize {
            1 + self.0.as_ref().map_or(0, |b| b.look())
        }
    }

    impl Look for Bar
    where
        &'static Foo: Look,
    {
        fn look(&self) -> usize {
            1 + self.0.map_or(0, |f| f.look())
        }
    }
}

#[test]
fn elided_self_type() {
    use elided::{Bar, Foo, Look};
    static INNER: Foo = Foo(None);
    let foo = Foo(Some(Box::new(Bar(Some(&INNER)))));
    assert_eq!((&foo).look(), 3);
}

#[decycle::decycle(flatten_bounds)]
mod elided_named {
    #[decycle]
    pub trait Look {
        fn look(&self) -> usize;
    }

    pub struct Foo(pub usize);
    pub struct Wrap<T>(pub T);

    // `Wrap<Self>: Look` is on a cycle through the impl below, which needs `Self: Copy`: the
    // rewritten impl states it with the elided lifetime of its header named.
    impl Look for &Foo
    where
        Self: Copy,
        Wrap<Self>: Look,
    {
        fn look(&self) -> usize {
            self.0
        }
    }

    impl<'a> Look for Wrap<&'a Foo>
    where
        &'a Foo: Look,
    {
        fn look(&self) -> usize {
            self.0.look() + 1
        }
    }
}

#[test]
fn elided_lifetime_named() {
    use elided_named::{Foo, Look, Wrap};
    let foo = Foo(4);
    assert_eq!((&foo).look(), 4);
    assert_eq!(Wrap(&foo).look(), 5);
}

// ----- bounds under for<..> ----------------------------------------------------------------------

/// `List` needs `Sub<'r>` for every `'r`, and `Sub<'r>` needs `List`: a cycle through a bound under
/// `for<'r>`, which rustc alone cannot prove (`E0275`).
#[decycle::decycle(flatten_bounds)]
mod hrtb {
    #[decycle]
    pub trait Tr<A> {
        fn depth(&self) -> usize;
    }

    pub struct List(pub Option<Box<Sub<'static>>>);
    pub struct Sub<'r>(pub &'r List);

    impl<A> Tr<A> for List
    where
        for<'r> Sub<'r>: Tr<A>,
    {
        fn depth(&self) -> usize {
            self.0
                .as_ref()
                .map_or(0, |s| 1 + <Sub<'_> as Tr<A>>::depth(s))
        }
    }

    impl<'r, A> Tr<A> for Sub<'r>
    where
        List: Tr<A>,
    {
        fn depth(&self) -> usize {
            1 + <List as Tr<A>>::depth(self.0)
        }
    }
}

#[test]
fn a_cycle_through_a_bound_under_for() {
    use hrtb::{List, Sub, Tr};
    static EMPTY: List = List(None);
    let list = List(Some(Box::new(Sub(&EMPTY))));
    assert_eq!(<List as Tr<u8>>::depth(&list), 2);
    assert_eq!(<Sub<'_> as Tr<()>>::depth(&Sub(&list)), 3);
}

// ----- a bound that a carried bound under for<..> states already -------------------------------

/// `Sub<'r, T>` needs `&'r T: Clone`, and the cycle through `for<'r> Sub<'r, T>` carries
/// `for<'r1> &'r1 T: Clone` into `Sub`'s impl. The two would be ambiguous to rustc (`E0283`), so
/// the one it states is dropped: `T` is the impl's own `T`, a fixed name.
#[decycle::decycle(flatten_bounds)]
mod instance_on_a_parameter {
    #[decycle]
    pub trait Tr<A> {
        fn depth(&self) -> usize;
    }
    pub struct List<T>(pub T, pub usize);
    pub struct Sub<'r, T>(pub &'r List<T>);

    impl<T, A> Tr<A> for List<T>
    where
        for<'r> Sub<'r, T>: Tr<A>,
    {
        fn depth(&self) -> usize {
            if self.1 == 0 {
                0
            } else {
                1 + <Sub<'_, T> as Tr<A>>::depth(&Sub(self))
            }
        }
    }

    impl<'r, T, A> Tr<A> for Sub<'r, T>
    where
        List<T>: Tr<A>,
        &'r T: Clone,
    {
        fn depth(&self) -> usize {
            let t: &'r T = &self.0 .0;
            let _copy = t.clone();
            self.0 .1 + 100
        }
    }
}

/// The same with an associated-type constraint on both, which must be the same.
#[decycle::decycle(flatten_bounds)]
mod instance_with_a_constraint {
    pub trait Show {
        type Out;
        fn out(&self) -> Self::Out;
    }
    impl Show for &u8 {
        type Out = u8;
        fn out(&self) -> u8 {
            **self
        }
    }
    #[decycle]
    pub trait Tr<A> {
        fn depth(&self) -> usize;
    }
    pub struct List(pub u8, pub usize);
    pub struct Sub<'r>(pub &'r List);

    impl<A> Tr<A> for List
    where
        for<'r> Sub<'r>: Tr<A>,
    {
        fn depth(&self) -> usize {
            if self.1 == 0 {
                0
            } else {
                1 + <Sub<'_> as Tr<A>>::depth(&Sub(self))
            }
        }
    }

    impl<'r, A> Tr<A> for Sub<'r>
    where
        List: Tr<A>,
        &'r u8: Show<Out = u8>,
    {
        fn depth(&self) -> usize {
            let v: u8 = Show::out(&&self.0 .0);
            v as usize + 100
        }
    }
}

/// The same with the bound spelled `Self: Clone`, which is `Sub<'a>: Clone`, with the self type
/// written and elided.
macro_rules! instance_through_self {
    ($m:ident, $($header:tt)*) => {
        #[decycle::decycle(flatten_bounds)]
        mod $m {
            #[decycle]
            pub trait Tr {
                fn depth(&self) -> usize;
            }
            pub struct List(pub Option<Box<List>>);
            #[derive(Clone, Copy)]
            pub struct Sub<'a>(pub &'a List);

            impl $($header)*
            where
                List: Tr,
                Self: Clone,
            {
                fn depth(&self) -> usize {
                    1 + self.clone().0.depth()
                }
            }

            impl Tr for List
            where
                for<'r> Sub<'r>: Tr,
            {
                fn depth(&self) -> usize {
                    self.0.as_ref().map_or(0, |l| Sub(&**l).depth())
                }
            }
        }
    };
}

instance_through_self!(instance_through_self_named, <'a> Tr for Sub<'a>);
instance_through_self!(instance_through_self_elided, Tr for Sub<'_>);

#[test]
fn a_stated_instance_is_dropped() {
    {
        use instance_on_a_parameter::{List, Tr};
        assert_eq!(<List<u8> as Tr<u8>>::depth(&List(1, 1)), 102);
    }
    {
        use instance_with_a_constraint::{List, Tr};
        assert_eq!(<List as Tr<u8>>::depth(&List(1, 1)), 102);
    }
    {
        use instance_through_self_named::{List, Tr};
        assert_eq!(List(Some(Box::new(List(None)))).depth(), 1);
    }
    {
        use instance_through_self_elided::{List, Tr};
        assert_eq!(List(Some(Box::new(List(None)))).depth(), 1);
    }
}
