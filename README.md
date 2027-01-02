<p align="center">
  <img src="https://raw.githubusercontent.com/yasuo-ozu/decycle/main/decycle.png" width="140" alt="decycle logo: a broken cycle escaping on a tangent">
</p>

# Decycle

[![Crates.io](https://img.shields.io/crates/v/decycle.svg)](https://crates.io/crates/decycle)
[![Documentation](https://docs.rs/decycle/badge.svg)](https://docs.rs/decycle)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](https://opensource.org/licenses/MIT)

Attribute macros for resolving circular trait obligations in Rust.

## Overview

Decycle provides one attribute macro, **`#[decycle]`**. It rewrites a module to break mutually
recursive trait bounds, so types and traits with circular dependencies compile.

## Quick Start

```toml
[dependencies]
decycle = "0.9.2"
```

### Cargo features

All features are on by default. A normal `std` user needs none of these flags.

| feature | default | what turning it **off** does |
| --- | --- | --- |
| `std` | on | Drops the re-entry registry, a `thread_local!` map. The ranked engine then needs `support_infinite_cycle = false`; otherwise the build fails with an error naming `UnboundedReentryRequiresTheDecycleStdFeature`. The structural engine is not affected. |
| `api` | on | Drops `decycle::{ranked, structural}`, the engines' entry points for macro authors. `no_std` needs it off. |
| `announce` | on | Drops `decycle::announce`, the re-export of [announce](https://docs.rs/announce) that `#[decycle]` on a trait outside a module uses. This feature works on a core-only target. |

**`no_std` needs `default-features = false`.** With the default features, `api` pulls
`decycle-impl` and `proc-macro2` into the target build, so a core-only target fails to build. Use:

```toml
[dependencies]
decycle = { version = "0.9.2", default-features = false }
# ... or, to use `#[decycle]` on traits outside a module:
# decycle = { version = "0.9.2", default-features = false, features = ["announce"] }
```

Turning `api` off does not make a native build smaller: `decycle-macro` always builds
`decycle-impl` for the host. The feature only keeps it off the target.

## Why Decycle?

Without decycle, circular trait obligations fail to compile. Here is a simple calculator parser:

```rust,compile_fail
trait Evaluate {
    fn evaluate(&self, input: &[&'static str], index: &mut usize) -> i32;
}

pub struct Expr;
pub struct Term;

// ERROR: Cannot prove Term: Evaluate
impl Evaluate for Expr
where
    Term: Evaluate,  // Expr depends on Term...
{
    fn evaluate(&self, input: &[&'static str], index: &mut usize) -> i32 {
        let left_val = Term.evaluate(input, index);
        let op = input[*index];
        *index += 1;
        let right_val = Term.evaluate(input, index);
        match op {
            "+" => left_val + right_val,
            "-" => left_val - right_val,
            _ => left_val,
        }
    }
}

// ERROR: Cannot prove Expr: Evaluate
impl Evaluate for Term
where
    Expr: Evaluate,  // ...and Term depends on Expr!
{
    fn evaluate(&self, input: &[&'static str], index: &mut usize) -> i32 {
        let token = input[*index];
        *index += 1;
        if token == "(" {
            let result = Expr.evaluate(input, index);
            *index += 1; // skip closing ')'
            result
        } else {
            token.parse::<i32>().unwrap()
        }
    }
}
```

`#[decycle]` breaks this cycle.

## Examples

### Basic Circular Dependencies

Put the cycle in a `#[decycle]` module, and mark the trait with `#[decycle]`:

```rust
# use decycle::decycle;
#[decycle]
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
            // same
            # let left_val = Term.evaluate(input, index);
            # let op = input[*index];
            # *index += 1;
            # let right_val = Term.evaluate(input, index);
            # match op {
            #     "+" => left_val + right_val,
            #     "-" => left_val - right_val,
            #     _ => left_val,
            # }
        }
    }

    impl Evaluate for Term
    where
        Expr: Evaluate,
    {
        fn evaluate(&self, input: &[&'static str], index: &mut usize) -> i32 {
            // same
            # let token = input[*index];
            # *index += 1;
            # if token == "(" {
            #     let result = Expr.evaluate(input, index);
            #     *index += 1; // skip closing ')'
            #     result
            # } else {
            #     token.parse::<i32>().unwrap()
            # }
        }
    }
}

fn main() {
    use calculator::Evaluate;
    let input = vec!["2", "+", "3"];
    let mut index = 0;
    assert_eq!(calculator::Expr.evaluate(&input, &mut index), 5);
}
```

### Using `use` to mark traits

To use a trait defined outside the module, mark its `use` item with `#[decycle]`. The trait
itself must also carry `#[decycle]` where it is defined:

```rust
# use decycle::decycle;

// can be defined out of the crate
#[decycle]
pub trait Evaluate {
    fn evaluate(&self, input: &[&'static str], index: &mut usize) -> i32;
}

#[decycle]
##[allow(dead_code)]
mod cycle {
    #[decycle]
    use super::{Evaluate};

    // ...
}
# fn main() {}
```

## Two algorithms

`#[decycle]` on a module uses one of two engines: the default **ranked** engine, or the
**structural** engine with `#[decycle(structural)]`.

| | `#[decycle]` (ranked) | `#[decycle(structural)]` |
| --- | --- | --- |
| Deep-recursion **runtime cost** | not zero-cost | **zero-cost** |
| **Unbounded depth** | only when `support_infinite_cycle = true` | always |
| Re-entry across **several instantiations** of a generic method | **✓** | ✗ |
| **`no_std`** | only when `support_infinite_cycle = false` *and* `default-features = false` | **✓** with `default-features = false` |
| **`#[track_caller]`** on a cyclic method | only when `support_infinite_cycle = false` | **✓** |
| Arg mentioning `Self`: **`impl Fn(&Self)`** (APIT) | **✓**, but see the next row | ✗ (use generics) |
| Generic arg instantiated with an **anonymous type** (closure, `async` block, `-> impl Trait` value) | ✗ when `support_infinite_cycle = true` (see the note below) | **✓** |
| Arg mentioning `Self`: **`fn(&Self)`** / **`&dyn Fn(&Self)`** | ✗ | **✓** |
| Non-`#[decycle]` **supertrait** on the trait | **✓** | ✗ |
| `#[decycle]` **supertrait** (another trait of the module, `trait Eval: Base`) | **✓** | only when the supertrait is cyclic on the same types |
| Third-party trait *in* the cycle | only when `#[decycle]`-annotated at its definition | **✓**  |
| Another member's **associated type** in a body (`<Stmt as Tr>::Error` is `Stmt`'s own) | through a qualified call (`<Stmt as Tr>::run(..)`) and the qualified paths around it; a method call, a call through the type (`Stmt::run(..)`) or on `Self` sees an opaque projection | **✓** |

> **Note on closures (ranked engine, unbounded mode only).** With `support_infinite_cycle = true`
> (the default), a cyclic method whose generic argument is a closure or an `async` block panics on
> its first call. The message contains "anonymous type". Named functions work. A non-capturing
> closure works once you cast it to a function pointer:
>
> ```rust
> use decycle::decycle;
>
> #[decycle]
> mod fold_m {
>     #[decycle]
>     pub trait Fold {
>         fn fold(&self, f: impl Fn(usize) -> usize, n: usize) -> usize;
>     }
>     pub struct A;
>     impl Fold for A
>     where
>         A: Fold,
>     {
>         fn fold(&self, f: impl Fn(usize) -> usize, n: usize) -> usize {
>             if n == 0 { f(0) } else { A.fold(f, n - 1) + 1 }
>         }
>     }
> }
>
> # fn main() {
> use fold_m::Fold;
> // Rejected at runtime (panic: "... anonymous type ..."): a closure.
> // fold_m::A.fold(|v| v + 7, 25);
> // Works, at any depth.
> assert_eq!(fold_m::A.fold((|v| v + 7) as fn(usize) -> usize, 25), 32);
> # }
> ```
>
> A capturing closure cannot be cast to a `fn` pointer. Pass its captures as normal arguments, or
> use `support_infinite_cycle = false`, which accepts closures. The structural engine accepts them
> too.

## How the engines work

<details>

<summary>Ranked traits</summary>

**The idea.** Each trait in the cycle gets a hidden "Ranked" twin with one extra type parameter,
the rank. The rank stands for the remaining recursion depth. Your impls are copied for the ranks,
and each rank calls only the rank below it. So the obligation is no longer circular, and the
compiler can solve it. The last rank is the **floor**. `support_infinite_cycle` selects what
happens there.

Smallest example (two mutually recursive traits):

```rust
# use decycle::decycle;

#[decycle]
trait A { fn a(&self) -> ::core::primitive::usize; }
#[decycle]
trait B { fn b(&self) -> ::core::primitive::usize; }

#[decycle]
mod cycle {
    #[decycle]
    use super::{A, B};

    struct Left(usize);
    struct Right(usize);

    impl A for Left where Right: B { fn a(&self) -> usize { self.0 + 1 } }
    impl B for Right where Left: A { fn b(&self) -> usize { self.0 + 1 } }
}
# fn main() {}
```

The expansion, simplified:

```rust
trait A { fn a(&self) -> usize; }
trait B { fn b(&self) -> usize; }

mod cycle {
    use super::{A, B};
    struct Left(usize);
    struct Right(usize);

    // Ranked helper traits (rank parameter breaks the direct cycle).
    trait ARanked<Rank> { fn a(&self) -> usize; }
    trait BRanked<Rank> { fn b(&self) -> usize; }

    // Delegate original traits to the ranked versions at the current rank.
    // (One impl per concrete self type, not a blanket impl over a bound type
    // parameter — each keeps only its own where-bound.) The rank literal's
    // nesting depth shown here is illustrative, not the default 10.
    impl A for Left where Self: ARanked<(((((((()),),),),),),)> {
        fn a(&self) -> usize { <Self as ARanked<(((((((()),),),),),),)>>::a(self) }
    }
    impl B for Right where Self: BRanked<(((((((()),),),),),),)> {
        fn b(&self) -> usize { <Self as BRanked<(((((((()),),),),),),)>>::b(self) }
    }

    // Ranked impls for the concrete types. Each also carries a `Self: XRanked<Rank>`
    // bound (one rank lower) — that is how the induction bottoms out at the floor.
    impl<Rank> ARanked<(Rank,)> for Left where Right: BRanked<Rank>, Self: ARanked<Rank> {
        fn a(&self) -> usize { self.0 + 1 }
    }
    impl<Rank> BRanked<(Rank,)> for Right where Left: ARanked<Rank>, Self: BRanked<Rank> {
        fn b(&self) -> usize { self.0 + 1 }
    }

    // Floor: the compile-time chain bottoms out here (see the paragraph below for
    // what actually happens here instead of `unimplemented!`).
    impl ARanked<()> for Left {
        fn a(&self) -> usize { unimplemented!("decycle: cycle limit reached") }
    }
    impl BRanked<()> for Right {
        fn b(&self) -> usize { unimplemented!("decycle: cycle limit reached") }
    }

    // The floor's twin at a rank no other rank unifies with, so that a call whose rank
    // nothing pins is ambiguous (E0283) instead of resolving to the floor.
    enum Decoy {}
    impl ARanked<Decoy> for Left {
        fn a(&self) -> usize { unreachable!() }
    }
    impl BRanked<Decoy> for Right {
        fn b(&self) -> usize { unreachable!() }
    }
}
# fn main() {}
```

**Past the floor (`support_infinite_cycle = true`, the default).** The floor calls the original
trait impl again, at the top rank, through a fn pointer. So recursion depth is limited only by the
stack, as in any recursive code. The pointers live in a **thread-local** registry: each frame
registers what its cycle needs before it recurses. This works for any cycle width, at any
`recurse_level >= 1`. Each instantiation of a generic method gets its own entry.

**What it costs.** A few thread-local map inserts per frame, and one lookup each time a call
crosses the floor (once every `recurse_level` levels).

**Where it stops instead.** Some shapes cannot be registered. Their floor panics with a clear
message, which does not affect other cycles or threads:

- a method instantiated with a **closure** or `async` block (see the note on closures above);
- a **generic method** reached from a **non-generic** caller, when no frame of that instantiation
  ran on this thread before the floor. The type argument is chosen inside the caller's body, so no
  frame can name it ("re-entry fn not registered"). A caller with the same generics works;
- an impl whose cyclic bound is on a **bare type parameter** (`impl<T: Cb> Ca for Wrap<T>`), called
  at a type that no bound in the module names (`Wrap<Wrap<Wrap<Leaf>>>`), when the floor comes two
  or more ranks below the call with only the frames of such impls in between. Their frames register
  nothing, and the public impl the call enters registers its own fn and its parameter's
  (`Wrap<Wrap<Leaf>>: Cb`), so a floor one rank down is covered. A wrapper that a bound names, such
  as `Wrap<Leaf>: Ca` or `(B, Leaf): Loop`, is registered by the frame of that bound, with each type
  below it. A public call at such a wrapper that would reach a floor through wrapper frames alone
  is a compile error (see below).

In the last case, the cycle still has no depth limit through its other impls.

Two limits of the registry hold for every shape:

- **Another thread.** The registry is per thread. A ranked body that calls into the cycle on another
  thread (`std::thread::scope(|s| { s.spawn(|| b.count()); })`) finds none of this thread's entries
  there, and can panic at the floor with "re-entry fn not registered".
- **Two types of one name: unsound.** An entry is keyed by the `type_name` of a marker type and a
  fingerprint of sizes and alignments. Two types with the same `type_name` and the same size and
  alignment get the same key, such as two block-local `struct S` in one fn (`struct S(Box<usize>)`
  and `struct S(usize)`). Then one can find the other's re-entry fn, and a call runs the wrong impl:
  a wrong result, or memory unsafety (a SIGSEGV from safe code). Give such types distinct names, or
  put them in modules of their own, or set `support_infinite_cycle = false` (with a `recurse_level`
  deep enough for your data), so that no registry is used.

**Side bounds of the impls a frame reaches.** A frame registers the re-entry fn of each impl its
bounds reach, which it can only if its own impl states that impl's side bounds. decycle copies them
over along the bounds, with the parameters renamed, `for<..>` bounds and bounds on `Self` included.
It cannot copy a trait bound that names a lifetime or a const parameter of the other impl, a
projection (`T::Out`), or an opt-out bound by path. A frame also cannot register an impl that
covers the bound only at some types: with `impl<T> Tr<(T, u8)> for B`, `B: Tr<V>` holds only when
`V` is a pair. Then that registration is left out, and another frame registers the fn where it can:
one further up the cycle, at the types the descent reaches there, or, for an impl's own fn, its
public impl when a call enters the cycle there. decycle follows each descent from a public entry at
`recurse_level`: through the bounds, calls on `Self`, supertrait methods called on another member,
and the wrappers the module implements. A public call at a wrapper that a bound names
(`Tr::f(&Some(Box::new(expr)))` with `Option<Box<Expr>>: Tr`) is such an entry too. If a run past
the floor could reach an impl before any frame registered its fn, decycle reports an error at the
bound instead of a panic at run time, with the side bound to add:

```text
error: decycle: past the floor, a call here finds no re-entry fn and panics: this impl does not
       state `crate::m::Leaf: Loop`, which proving this bound needs, so it cannot register the
       re-entry fn
         = help: add `crate::m::Leaf: Loop` to this impl's `where` clause, or set
           `support_infinite_cycle = false` to stop at a fixed depth (`recurse_level`)
```

A note names the impl at which such a run enters the cycle, and, where there is one, the
`recurse_level` from which a frame that registers the fn always comes first. For a public call at a
wrapper, the error is at the bound that names the wrapper; raising `recurse_level` as it says puts
a frame of a cycle member first.

decycle reads a call on `Self` from the body. A call is on `Self` when its receiver is `self`,
`*self`, `&self` or `&mut self`, a local bound to one of them (`let s = &*self;`), or a value of the
impl's own type (`Self(..)`, `A(x)`, `Self::new()`), or when its qualified type or first argument is
(`<Self as Tr>::f(..)`, `Tr::f(self)`). A call on another member (`B.step(n)`, `<B as Tr>::f(b)`) or
on a closure's parameter goes down a bound, and a body with a single call of the cycle's methods
either calls `Self` or goes down a bound, never both. A call on a field of `self` (which may be a
`Box<Self>`), one that names no type (`Tr::f()`), or one inside a macro whose expansion decycle
cannot see may be on `Self`. If that makes a run unsafe, the error points at the call: write its
qualified path (`<B as Tr>::f(..)`). A value of the impl's own type that decycle does not see as one
(a closure's parameter of type `&Box<Self>`) is read as a call down a bound; call it as
`<Self as Tr>::f(..)` there.

**At the floor (`support_infinite_cycle = false`).** Nothing is emitted for run time; this is the
zero-cost mode. A call that recurses deeper than `recurse_level` panics with "decycle: cycle limit
reached".

**Calls whose rank nothing pins.** In an impl body, a call of a `#[decycle]` trait's method goes to
the ranked twin, at the rank that the impl's bounds give it. A call on a type that the impl has no
bound for has no rank. For example, `self.base()` in `impl Eval for Expr` without a `Self: Base`
bound fails with `E0283` ("type annotations needed", on `…BaseRanked…<_>`). Fix it with any of:

- a bound: `impl Eval for Expr where Term: Base, Self: Base`;
- a supertrait: `trait Eval: Base`, whose ranked twin carries `Base`'s at the same rank;
- a call by path, through the public trait: `crate::m::Base::base(self)`.

**Calls on a type outside the cycle.** Only the cycle members implement the ranked twin. A qualified
call names its type, so `<Leaf as Eval>::eval(&leaf)`, with the premise `Leaf: Eval`, goes to the
public trait, as the premise does. A member, bare or `self::` (`<self::B as Eval>`), stays on the
ranked twin, except as the next paragraph says. A call that names no type (`Eval::eval(&leaf)`) and
a method call (`leaf.eval()`) go to the ranked twin, and fail with `E0277` and `E0599`. Name the
type, or the trait by its path (`crate::m::Eval::eval(&leaf)`).

**Associated types of other members.** Through the ranked twin, another member's associated type is
opaque in a body: at a generic rank, rustc knows only the trait's bounds on it. So a qualified call
on a member of a method whose signature names an associated type (`<Stmt<S> as Tr<A>>::run(a)` with
`fn run(a: &A) -> Result<Self, Self::Error>`) goes to the public trait. There the type is the
member's own, so `<Stmt<S> as Tr<A>>::run(a)?` can convert `Stmt`'s error. Such a call enters the
cycle again from the top, so it never reaches the floor. The qualified paths on the same member and
trait go there too, so that they name the type the call returns: those in the same body
(`let r: Result<Stmt<S>, <Stmt<S> as Tr<A>>::Error> = <Stmt<S> as Tr<A>>::run(a)`), and those in the
impl's associated types and signatures (`type Error = <Stmt<S> as Tr<A>>::Error;`). Everything else
stays on the ranked twin: a call that names no associated type; a qualified path on a member that no
such call names, so that it agrees with a method call's result
(`let r: .. <Stmt<S> as Tr<A>>::Error = stmt.run(a)`); a call on `Self`, and on a member whose impl
bounds a bare parameter (`impl<A, T: Tr<A>> Tr<A> for Wrap<T>`), since the ranked copy cannot prove
their public impl (for `Self`, name the trait by its path: `<Self as crate::m::Tr<A>>::run(a)`). A
method call (`stmt.run(..)`) and a call through the type (`Stmt::<S>::run(a)`) stay on the ranked
twin too: decycle cannot tell from the syntax which trait they call, and an inherent method of the
same name would come first. So do not mix the two on one member in a body whose types must agree
(`CHANGELOG.md` lists the shapes). As on the structural engine, a conversion that rustc would infer
from the trait's bound on the opaque type (`.map_err(Into::into)?`) may need its target named
(`.map_err(String::from)?`) after a call that goes to the public trait. A binding on the bound
(`Stmt<S>: Tr<A, Error = String>`) works too, but on a two-member cycle with a binding on both
bounds, a method call overflows (`E0275`) on stable.

**Bounds on wrapper types.** A bound on a wrapper, such as `(B, crate::other::Leaf): Loop`, becomes
a bound on the bare cycle members inside it (`B: Loop`). The other parts get no bound, so a body
that calls `Leaf` itself fails with `E0283`.

If the module implements the wrapper itself (`impl<X: Loop, Y: Loop> Loop for (X, Y)`), the engine
keeps the whole bound, and adds what that impl needs of the other parts as premises
(`crate::other::Leaf: Loop`). The members inside are bounded only as far as that impl needs them:
with `impl<X, Y> Loop for (X, Y)`, `(B, u8): Loop` asks nothing of `B`, so the impl naming the pair
does not get `B`'s side bounds. A member that a body calls itself is bounded all the same, as Rust
needs `B: Loop` for `B.step(n)` or `<B as Loop>::step(&B, n)`. decycle sees such a call only where
the value or the qualified type is plainly `B`; for any other call on `B`, write `B: Loop` too. Then
`(B, crate::other::Leaf).step(n)` works at any depth. For this,
each part outside the cycle gets a ranked impl, which must not overlap another impl. So name each
part by its path, once. A part named through a `use .. as` rename, a type alias or a relative path,
a part named in two ways, or a part whose path ends like a type the module implements
(`crate::other::Wrap<u8>` beside `impl<T: Loop> Loop for Wrap<T>`) fails with `E0283`. A type the
module implements, named by its path (`::std::vec::Vec<u8>` beside `impl<T: Loop> Loop for Vec<T>`),
is a premise on the public trait. That premise fails with `E0277` (on `u8`): the module's impl for
`Vec<T>` is ranked, and `u8` is outside the module. Write `Vec<u8>`, which makes it a cycle member.
decycle cannot see a type alias declared outside the module: if it names the same type as another
path in the module, the build fails with `E0119`. A wrapper implemented outside the module can be
called by path only: `<(B, Leaf) as crate::m::Loop>::step(&(B, Leaf), n)`.

A named wrapper the module implements works the same way. With
`impl<X: Loop, Y: Loop> Loop for Pair<X, Y>` in the module, `Pair<B, crate::other::Leaf>: Loop`
stays as written and gets the premise `crate::other::Leaf: Loop`. The impl naming the pair also
gets `B`'s side bounds, since the pair's impl bounds `X`, as it would for `B: Loop`. A part that
the module implements too is read through its own impl: `Pair<Group<Open, B, Close>, Leaf>: Loop`
gets premises on `Open`, `Close` and `Leaf`. Under a `for<..>` binder only the wrapper's own parts
get premises: the bound fails with `E0277` until you write the others by hand
(`for<'r> Pair<&'r B, &'r Leaf>: Loop` with `impl<'x, X: Loop> Loop for &'x X` needs
`crate::other::Leaf: Loop`), and then it runs past the floor as without a binder. A part that is a
projection (`<H as Delims>::Open`) gets no premise, and the ranked engine cannot rank a call through
it, so the bound fails with `E0277`; use `#[decycle(structural)]` there. Do not also write the
wrapped bound by the trait's path (`Pair<B, Leaf>: crate::m::Loop`): it names `B`, so rustc proves
it through `B`'s impl, which is the cycle again (`E0275`).

</details>


<details>
<summary> The structural unroll (`#[decycle(structural)]`) </summary>

This engine emits **nothing for run time**. Everything is resolved at compile time.

```rust
# use decycle::decycle;

#[decycle(structural)]
mod ast {
    #[decycle]
    pub trait Eval {
        fn eval(&self) -> i64;
    }

    pub enum Expr {
        Lit(i64),
        Node(Option<Box<Expr>>),
    }

    impl Eval for Expr
    where
        Expr: Eval, // the cyclic obligation
    {
        fn eval(&self) -> i64 {
            match self {
                Expr::Lit(n) => *n,
                Expr::Node(c) => 1 + c.as_ref().map_or(0, |x| x.eval()),
            }
        }
    }
}

fn main() {
    use ast::Eval;
    let e = ast::Expr::Node(Some(Box::new(
        ast::Expr::Node(Some(Box::new(ast::Expr::Lit(3)))),
    )));
    assert_eq!(e.eval(), 5);
}
```

**The idea.** Each cycle-member type `Xxx` gets a `#[repr(transparent)]` twin
`__XxxTerm(pub Xxx)`. The twin has the same layout and visibility, but it is a *different type* for
the trait solver. The impl moves to the twin without its cyclic `where` bounds, and that breaks the
cycle. Your own type then calls the twin through a cast between the two same-layout types.

**Why your code still reads the same.** The method body is not rewritten. It moves, unchanged, to
a private local trait implemented for your own type. So `self`, `Self` and constructors mean the
same as before. The cyclic bound stays on that local impl, where it still helps type inference.

Cycles across traits (`Expr: Eval → Expr: Size → Expr: Eval`) work the same way.

The expansion of the example above (simplified, real internal names):

```rust,ignore
mod ast {
    #[inline]
    unsafe fn __decycle_cast<A, B>(a: A) -> B {
        // `a` is parked in `ManuallyDrop` and never moved again, so the bitwise copy is the
        // only owner. (Moving `a` into a `forget` *after* the copy would retag any `Box`
        // inside it and invalidate the value just produced.)
        let a = ::core::mem::ManuallyDrop::new(a);
        ::core::mem::transmute_copy::<::core::mem::ManuallyDrop<A>, B>(&a)
    }

    pub trait Eval { fn eval(&self) -> i64; }
    pub enum Expr { Lit(i64), Node(Option<Box<Expr>>) }

    // one #[repr(transparent)] terminator per cycle-member type
    #[repr(transparent)]
    pub struct __ExprTerm(pub Expr);

    // the body lives on the terminator, via a local trait impl'd for the *natural* type
    impl Eval for __ExprTerm {
        fn eval(&self) -> i64 {
            trait __DecycleBody: Sized { fn __run(&self) -> i64; }
            impl __DecycleBody for Expr
            where
                Expr: Eval, // bare cyclic bound kept here (resolves on-sight)
            {
                fn __run(&self) -> i64 {
                    match self { // ← ORIGINAL body, verbatim (`self`/`Self` unchanged)
                        Expr::Lit(n) => *n,
                        Expr::Node(c) => 1 + c.as_ref().map_or(0, |x| x.eval()),
                    }
                }
            }
            unsafe {
                __decycle_cast(<Expr as __DecycleBody>::__run(
                    &*(self as *const Self as *const Expr),
                ))
            }
        }
    }

    // the natural type delegates to its terminator (same layout → the cast is exact)
    impl Eval for Expr {
        fn eval(&self) -> i64 {
            unsafe {
                __decycle_cast(<__ExprTerm as Eval>::eval(
                    &*(self as *const Self as *const __ExprTerm),
                ))
            }
        }
    }
}
```

**Supported:**

- self, multi-type, multi-root and **cross-trait** cycles;
- every receiver: `&self`, `&mut self`, `self`, `self: Box<Self>`;
- method generics, but not one whose bound mentions `Self` (`F: Fn(&Self)`). Use `fn(&Self)`,
  `&dyn Fn(&Self)`, or the ranked engine;
- argument-position `impl Trait`, destructured parameters, associated types and consts;
- several `#[decycle]` traits on one type, and `unsafe` traits;
- a third-party trait brought in with `#[decycle] use` and implemented for your own types;
- methods that take a `&mut dyn Trait` argument;
- a wrapped cyclic bound such as `Box<Stmt>: Tr`. Decycle checks at compile time that
  `Box<T>: Tr` holds for every `T: Tr`.

**Limitations.** The cast works on one concrete type, so a cycle cannot recurse across **several
instantiations** of a generic method. Use the ranked engine for that. See
[Two algorithms](#two-algorithms) for the full comparison.

</details>

### Comparison with `coinduction`

The [coinduction](https://crates.io/crates/coinduction) crate
([docs.rs](https://docs.rs/coinduction)) solves the same problem in another way. It expands all
related bounds into one flat set, which removes the loop at the type level.

## Attribute Arguments

- **Module**:
  - `#[decycle::decycle(structural, module = path, recurse_level = N, support_infinite_cycle = true|false, decycle = path)]`
  - `structural`: use the structural engine instead of the ranked one (see
    [Two algorithms](#two-algorithms)). It cannot be combined with `recurse_level` or
    `support_infinite_cycle`.
  - `recurse_level`: the expansion depth (default 10, at least 1). Ranked engine only.
  - `support_infinite_cycle`: let recursion go past the floor (default `true`). Ranked engine
    only.
  - `decycle`: the path to this crate, if it is not `::decycle`.
  - `module`: the absolute path of the annotated module, such as `module = crate::path::to::m`
    (`$crate` and `::` through `extern crate self as ..` work too). A path that is not this
    module's is an error. Once the cycle is solved, each bare or `self::` name of a type or trait
    declared directly in the module becomes `path::X` in the items emitted as written (types,
    traits, fns, consts, statics, and the impls the engines do not take over). So an item in the
    module can carry [`#[announce]`](https://docs.rs/announce), which needs absolute paths, and
    still use bare names. Fn bodies, macro invocations, nested modules, imported names and names
    shadowed by a generic parameter are left as written. The rewrite reads syntax only: a type
    under an inactive `#[cfg]` still counts as declared, and a type declared by a macro does not.
  - The module must be inline and must not be empty. The ranked engine also needs a `#[decycle]`
    trait or `use` in it; the structural engine leaves a module without one unchanged.
- **Naming cycle participants** (both engines):
  - A cycle participant is read only by the name the module gives it: bare, or with `self::`. This
    applies to the trait and self type of an impl, and to the trait and types of a bound. A trait
    or type written as another path (`impl crate::m::Eval for X`, `impl super::Eval for X`,
    `where crate::m::Term: Eval`) is the **opt-out**. It is left as written, so a cycle through it
    fails with `E0275`, which may name internal `…Ranked` traits. This holds for a type the module
    imports as well (`use crate::p1::B;` with `where crate::p1::B: Eval`). For bounds on wrapper
    types, see *Bounds on wrapper types* above.
  - A type that reaches the module through a `macro_rules!` fragment (`$t:ty`) is read as the same
    tokens written out, in an impl's self type, trait and bounds. A `dyn A + B` fragment behind `&`
    (`&'static $t`) is emitted as `&'static (dyn A + B)`.
  - With `module`, the ranked engine reports such a cycle itself when it is sure of it: a bound
    that names one of the module's own structs, enums or unions by its path (`crate::m::C`), where
    `C`'s impl leads back to the impl with the bound through impls without generics:

    ```text
    error: decycle: `crate::m::C` names `C` of this module by its path, so this bound is left as
           written, but `C`'s impl of `Loop` leads back to this impl (`A` → `C` → `A`): rustc
           cannot prove that cycle (E0275)
             = help: write `C` to make the bound part of the cycle decycle breaks
    ```

    Other chains (through a generic impl, a type with arguments, an impl under `#[cfg]` or another
    trait) are left to rustc. A chain with more bare bounds than `recurse_level` reaches the floor
    first, so rustc does not overflow. But past the floor, its frames cannot state the bound the
    chain opts out of, so they cannot register the floor's re-entry fn. That is an error too (see
    "Side bounds of the impls a frame reaches"), unless `support_infinite_cycle = false`.
- **Bounds on a member's associated type** (both engines): a bound such as
  `<Stmt<S> as Tr<A>>::Error: Into<String>` is an error when `Stmt`'s impl of `Tr` leads back to
  the impl with the bound. To prove it, rustc normalizes the projection through `Stmt`'s impl,
  which needs the bound again, and overflows (`E0275`). Bound the associated type on the trait
  (`type Error: Into<String>;`), or give its type in the bound on the member
  (`Stmt<S>: Tr<A, Error = String>`):

  ```text
  error: decycle: this bound names `<Stmt<S> as Tr<A>>::Error`, an associated type of `Stmt`,
         whose impl of `Tr` leads back to this impl (`Expr` → `Stmt` → `Expr`): rustc cannot
         prove such a bound (E0275)
           = help: bound the associated type on the trait (`type Error: Into<String>;`), or give
             its type in the bound on the member (`Stmt<S>: Tr<A, Error = String>`)
  ```

  A bound on the impl's own associated type (`Self::Error: Into<String>`) is an error too. A bound
  on a projection of a type parameter (`T::Out: Clone`), or of a type whose impl does not lead back,
  is left as written. The projection is read against each impl of the module that may be its
  (`<Stmt as Tr<u16>>::Error` against `impl Tr<u16> for Stmt`, not against `impl Tr<u8> for Stmt`).
- **Trait** (outside a module):
  - `#[decycle::decycle(decycle = path)]` announces the trait with
    [`#[announce]`](https://docs.rs/announce)
    (`#[announce(announce = path::announce, allow_std_prelude = true)]`), so that `#[decycle] use`
    can bring it into a module from any crate. Paths in the trait must be absolute (`crate::..`,
    `::krate::..`), except std prelude names (`Vec`, `Option`, `Clone`). For announce's own
    options, write `#[decycle::announce::announce(announce = ::decycle::announce, ..)]` instead.
  - `decycle::check` (optional, an option of `#[announce]`) rejects at the trait definition what a
    module cannot accept: `async fn`, return-position `impl Trait`, and defaulted generics.
    `decycle::check(structural)` allows defaulted generics.

## Contributing

Contributions are welcome. Please open an issue or PR.

## License

MIT
