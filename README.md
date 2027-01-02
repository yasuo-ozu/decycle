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
| `unroll_traits` | on | Drops the default engine, `unroll_traits`, and its code. A module must then name another engine, as in `#[decycle(wrap_types)]`: `#[decycle]` alone is an error that says so. Also drops `decycle::unroll_traits` and the re-entry registry, which is all that `std` is for. The `wrap_types` engine has no feature: it is always there. |
| `flatten_bounds` | on | Drops the `flatten_bounds` engine and its code. A module that names it, `#[decycle(flatten_bounds)]`, is then an error that says so. Also drops `decycle::flatten_bounds`, and the part of `decycle::analysis` that reads announce data (`analyze_announced`, `fetch_announced`, `read_announced` and their types). |
| `std` | on | Drops the re-entry registry, a `thread_local!` map. The `unroll_traits` engine then needs `support_infinite_cycle = false`; otherwise the build fails with an error naming `UnboundedReentryRequiresTheDecycleStdFeature`. The `wrap_types` engine is not affected. |
| `api` | on | Drops `decycle::{unroll_traits, wrap_types, flatten_bounds}`, the engines' entry points for macro authors (and their old names, `decycle::{ranked, structural}`), and `decycle::analysis`. `no_std` needs it off. |
| `announce` | on | Drops `decycle::announce`, the re-export of [announce](https://docs.rs/announce) that `#[decycle]` on a trait outside a module uses. This feature works on a core-only target. |

**`no_std` needs `default-features = false`.** With the default features, `api` pulls
`decycle-impl` and `proc-macro2` into the target build, so a core-only target fails to build. Use:

```toml
[dependencies]
decycle = { version = "0.9.2", default-features = false, features = ["unroll_traits"] }
# ... or, to use `#[decycle]` on traits outside a module:
# decycle = { version = "0.9.2", default-features = false, features = ["unroll_traits", "announce"] }
```

`default-features = false` turns the engines off too, so `features = ["unroll_traits"]` turns the
default engine back on. Add `"flatten_bounds"` for `#[decycle(flatten_bounds)]` modules. Leave
both out if every module is `#[decycle(wrap_types)]`.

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

To use a trait defined outside the module, mark its `use` item with `#[decycle]`. With the default
engine (and with `flatten_bounds`), the trait itself must also carry `#[decycle]` where it is
defined (see [What to annotate](#what-to-annotate)):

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

`#[decycle]` on a module uses one of two engines. Each is named by what it does to break the cycle:

- **`unroll_traits`**, the default (`#[decycle]`, or `#[decycle(unroll_traits)]`), copies each
  trait of the cycle once per depth level. Each copy calls the level below, so no obligation is
  circular.
- **`wrap_types`** (`#[decycle(wrap_types)]`) wraps each type of the cycle in a
  `#[repr(transparent)]` twin type, and moves the impl onto the twin, without its cyclic bounds.

A third engine, `#[decycle(flatten_bounds)]`, works in another way: see
[The flatten-bounds engine](#the-flatten-bounds-engine).

`structural` is the old name of `wrap_types`. `#[decycle(structural)]` still works, but it warns,
and it will be removed in a later release.

| | `#[decycle]` (`unroll_traits`) | `#[decycle(wrap_types)]` |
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
| Another member's **associated type** in a body (`<Stmt as Tr>::Error` is `Stmt`'s own) | only through the trait's path (`<Stmt as crate::m::Tr>::run(..)`); by the bare name it is an opaque projection | **✓** |

> **Note on closures (`unroll_traits`, unbounded mode only).** With `support_infinite_cycle = true`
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
> use `support_infinite_cycle = false`, which accepts closures. The `wrap_types` engine accepts
> them too.

## What to annotate

What you write for each part of a cycle, with each engine. The numbers point to the reasons below.

| | `unroll_traits` (the default) | `wrap_types` | `flatten_bounds` |
| --- | --- | --- | --- |
| The module | `#[decycle]` on the module (or `#[decycle(unroll_traits)]`) | `#[decycle(wrap_types)]` on the module | `#[decycle(flatten_bounds)]` on the module |
| A trait of the cycle, defined in the module | `#[decycle]` on the trait | `#[decycle]` on the trait | `#[decycle]` on the trait |
| A trait of the cycle, defined outside the module (in this crate or another) | `#[decycle]` on the trait where it is defined, and `#[decycle] use path::Tr;` in the module (1) | `#[decycle] use path::Tr;` in the module. Nothing where the trait is defined (2) | `#[decycle]` on the trait where it is defined (or `#[announce]` with its rules), and `#[decycle] use path::Tr;` in the module (4) |
| A third-party trait you cannot change (`core::fmt::Display`, say) | A stand-in for it, announced in your crate, and `#[decycle] use` of the stand-in (1) | `#[decycle] use path::Tr;` in the module (2) | A stand-in for it, announced in your crate (with the trait's rules, if it needs any), and `#[decycle] use` of the stand-in (4) |
| A wrapper type from outside the module (`Box`, `Vec`, a type of another module) | Nothing (3) | Nothing. A bound on it (`Box<B>: Tr`) needs it to implement the trait (3) | A rule for it on the trait (`(Vec<$t:ty>) => { $t: Tr }`), or its impl of the trait in the module. For a type of another `#[decycle(flatten_bounds)]` module: `#[announce]` on the type there, and `#[decycle] use path::Type;` in the module (5) |

Why:

1. `unroll_traits` copies each trait of the cycle into ranked twins (`TrRanked<Rank>`, one per
   level), so it needs the trait's whole definition. A trait in the module is right there. For one
   outside, `#[decycle]` where it is defined announces it (it is
   [`#[announce]`](https://docs.rs/announce) underneath, and needs the `announce` feature), and
   `#[decycle] use` fetches the definition. Without it, the `use` fails with "cannot find macro
   `Tr`". A trait you cannot change gets a stand-in: the same trait, declared in your crate with
   `#[decycle::announce::announce(announce = ::decycle::announce, mock = path::to::Tr)]`. The
   module's impls still implement the real trait. [announce-std](https://docs.rs/announce-std) has
   stand-ins for std traits, such as `announce_std::fmt::Display`.
2. `wrap_types` never copies a trait. It moves your impls onto twin types, with the signatures
   written in your impls. So `#[decycle] use` only tells it which trait is in the cycle, and the
   trait needs nothing where it is defined, wherever that is.
3. With `unroll_traits` and `wrap_types`, a type that is not in the cycle needs nothing.
   `unroll_traits` peels a bound on a wrapper down to the cycle types inside it (`Vec<B>: Tr`
   becomes `B: Tr`). `wrap_types` keeps the bound as it is, so the wrapper must implement the
   trait for what it holds, as `impl<T: Tr> Tr for Box<T>` does. decycle checks this at compile
   time.
4. `flatten_bounds` never copies a trait, and leaves your methods as written: it only rewrites
   `where` clauses. But it reads the [rules](#rules) of each trait from the trait's announcement,
   so `#[decycle] use` fetches it, as with `unroll_traits`. Without an announcement, the `use`
   fails with "cannot find macro `Tr`". `#[decycle]` on the trait announces it with no rules. For
   rules, write `#[announce]` with `meta = decycle::rules(..)` instead. A stand-in can carry the
   rules of the real trait in the same way.
5. `flatten_bounds` follows a bound only through an impl of the module, a rule of its trait, or an
   impl of an announced type. It does not look at impls outside the module, such as
   `impl<T: Tr> Tr for Vec<T>`: a rule says what such an impl needs. A type of another
   `#[decycle(flatten_bounds)]` module carries its impls in its announcement. A bound that none of
   these matches is left as written. rustc then proves it, and reports `E0275` if it closes a
   cycle. As with `wrap_types`, the wrapper must still implement the trait.

## How the engines work

<details>

<summary>Unroll traits (`#[decycle]`)</summary>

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
- an impl whose cyclic bound is on a **bare type parameter** (`impl<T: Cb> Ca for Wrap<T>`);
- an impl whose siblings need a side bound that cannot be carried over to it: one naming `Self`, or
  a trait bound naming a lifetime, a `for<..>` or a const parameter.

In the last two cases, the cycle still has no depth limit through its other impls.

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

**Bounds on wrapper types.** A bound on a wrapper, such as `(B, crate::other::Leaf): Loop`, becomes
a bound on the bare cycle members inside it (`B: Loop`). The other parts get no bound, so a body
that calls `Leaf` itself fails with `E0283`.

If the module implements the wrapper itself (`impl<X: Loop, Y: Loop> Loop for (X, Y)`), the engine
keeps the whole bound, and adds what that impl needs of the other parts as premises
(`crate::other::Leaf: Loop`). Then `(B, crate::other::Leaf).step(n)` works at any depth. For this,
each part outside the cycle gets a ranked impl, which must not overlap another impl. So name each
part by its path, once. A part named through a `use .. as` rename, a type alias or a relative path,
a part named in two ways, or a part that the module's impls may implement fails with `E0283` (by
path: `E0277`). decycle cannot see a type alias declared outside the module: if it names the same
type as another path in the module, the build fails with `E0119`. A wrapper implemented outside the
module can be called by path only:
`<(B, Leaf) as crate::m::Loop>::step(&(B, Leaf), n)`.

</details>


<details>
<summary>Wrap types (`#[decycle(wrap_types)]`)</summary>

This engine emits **nothing for run time**. Everything is resolved at compile time.

```rust
# use decycle::decycle;

#[decycle(wrap_types)]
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
  `&dyn Fn(&Self)`, or the `unroll_traits` engine;
- argument-position `impl Trait`, destructured parameters, associated types and consts;
- several `#[decycle]` traits on one type, and `unsafe` traits;
- a third-party trait brought in with `#[decycle] use` and implemented for your own types;
- methods that take a `&mut dyn Trait` argument;
- a wrapped cyclic bound such as `Box<Stmt>: Tr`. Decycle checks at compile time that
  `Box<T>: Tr` holds for every `T: Tr`.

**Limitations.** The cast works on one concrete type, so a cycle cannot recurse across **several
instantiations** of a generic method. Use the `unroll_traits` engine for that. See
[Two algorithms](#two-algorithms) for the full comparison.

</details>

### Comparison with `coinduction`

The [coinduction](https://crates.io/crates/coinduction) crate
([docs.rs](https://docs.rs/coinduction)) solves the same problem in another way. It expands all
related bounds into one flat set, which removes the loop at the type level.
`#[decycle(flatten_bounds)]` does the same: see
[The flatten-bounds engine](#the-flatten-bounds-engine).

## The flatten-bounds engine

`#[decycle(flatten_bounds)]` solves a module the way the
[coinduction](https://crates.io/crates/coinduction) crate does. It does not peel bounds. It builds
the graph of what each impl needs, from what the module and the definitions it uses say, and finds
the cycles in it. Each bound on a cycle is replaced by the bounds that the cycle needs outside
itself. The output is your impls with new `where` clauses: no helper trait, no cast, nothing at
run time. It leaves the methods as written, so the limits in the table above that come from
rewriting them do not apply to it (it accepts `async fn` and return-position `impl Trait` too).

A bound on a trait of the module is followed only through:

- an impl of the module;
- a **rule** of the trait, written where the trait is defined;
- an impl of an **announced type**, which another `#[decycle(flatten_bounds)]` module exports.

A bound that none of them matches is left as written, and rustc proves it. So
`Vec<Box<Stmt>>: Size` closes a cycle only if `Size` has rules for `Vec` and `Box`:

```rust
use decycle::decycle;

// The rules of `Size`: its impls for `Vec<T>` and `Box<T>` need `T: Size`.
#[decycle::announce::announce(
    announce = ::decycle::announce,
    allow_std_prelude = true,
    meta = decycle::rules(
        (Vec<$t:ty>) => { $t: Size },
        (Box<$t:ty>) => { $t: Size }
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

// `Tree` is announced: its announcement carries its impl, `Vec<T>: Size`.
#[decycle(flatten_bounds)]
pub mod trees {
    #[decycle]
    use super::Size;

    #[decycle::announce::announce(announce = ::decycle::announce)]
    pub struct Tree<T>(pub ::std::vec::Vec<T>);

    impl<T> Size for Tree<T>
    where
        Vec<T>: Size,
    {
        fn size(&self) -> usize {
            1 + self.0.size()
        }
    }
}

#[decycle(flatten_bounds)]
pub mod ast {
    #[decycle]
    use super::Size;
    // An announced type: the bounds on it follow its impl.
    #[decycle]
    use super::trees::Tree;

    pub struct Block(pub Tree<Box<Stmt>>);
    pub enum Stmt {
        Leaf,
        Block(Block),
    }

    // `Tree<Box<Stmt>>` -> `Vec<Box<Stmt>>` (the impl of `Tree`) -> `Box<Stmt>` (the rule of
    // `Vec`) -> `Stmt` (the rule of `Box`) -> `Block`: a cycle, which is broken.
    impl Size for Block
    where
        Tree<Box<Stmt>>: Size,
    {
        fn size(&self) -> usize {
            self.0.size()
        }
    }

    impl Size for Stmt
    where
        Block: Size,
    {
        fn size(&self) -> usize {
            match self {
                Stmt::Leaf => 1,
                Stmt::Block(b) => b.size(),
            }
        }
    }
}

fn main() {
    use ast::{Block, Stmt};
    use trees::Tree;
    let inner = Block(Tree(vec![Box::new(Stmt::Leaf)]));
    let block = Block(Tree(vec![Box::new(Stmt::Leaf), Box::new(Stmt::Block(inner))]));
    // Tree(1) + Leaf(1) + [Tree(1) + Leaf(1)]
    assert_eq!(block.size(), 4);
}
```

Without a rule for `Vec`, `Vec<Box<Stmt>>: Size` stays in the `where` clause as written. rustc then
proves it with the impl for `Vec<T>`, which leads back to `Block`, and reports `E0275`, as it would
without decycle.

What a cycle needs includes the implicit `T: Sized` of each type parameter of its impls that is
not `?Sized`, and of each type metavariable of its rules. So when an impl with `T: ?Sized` is on a
cycle with an impl that needs `T: Sized`, the first impl gets `T: Sized` too, as rustc would
require. Such a bound is left out where it holds anyway: on a parameter of the impl that is not
`?Sized`, a reference, a primitive type, `Box`, `Vec` and the like, or a struct, enum or union of
the module that is always sized. On a type of another module it is stated (`Pair<Node>: Sized`).
It holds for every sized type.

The module marks its traits as the other engines do: `#[decycle] trait ..` in the module, or
`#[decycle] use path::Trait;`. A trait used with `#[decycle] use` must be announced (`#[decycle]` on
a trait outside a module announces it). For its rules, write announce's attribute yourself, as
above.

### Rules

A rule says which bounds the impl of the trait for some types has. It is a `META` element of the
announced trait: `meta = decycle::rules((<pattern>) => { <predicates> }, ...)`. A trait of the
module can have rules too: announce it with them.

- The pattern is a type. In it, `$t:ty` (or just `$t`) stands for any type, `$l:lifetime` for any
  lifetime, and `$n:expr` for a const value (`[$t:ty; $n:expr]`).
- The predicates are `where` predicates, with the metavariables of the pattern. They may also name
  the generic parameters of the trait: a rule of `Tr<S>` is matched against the arguments of the
  bound, so `(($a:ty, $b:ty)) => { $a: Tr<S>, $b: Tr<S> }` works for any `S`.
- The pattern is compared with the type as the bound writes it: `Vec<$t:ty>` matches `Vec<A>`,
  but not `::std::vec::Vec<A>`.
- A type metavariable is `Sized`, as a type parameter of an impl is. For a type that may be
  unsized, write `$t: ?Sized`, as the impl writes `T: ?Sized`.
- A predicate names a trait of the module by any path that ends in its name (`Size`,
  `crate::Size`, `::krate::Size`). A lifetime bound (`$t: 'static`) is kept on the impls whose
  cycle needs it.
- The predicates may reach the `where` clauses of the module that uses the trait, so write every
  other name by its absolute path (`crate::defs::Helper`, `::core::fmt::Debug`). A relative name
  such as `Helper` would mean another item there, so it is an error at the `#[decycle] use` that
  brings in the trait. The metavariables, the parameters of the trait, primitive types, and the
  types and traits of the prelude (`Box`, `Vec`, `Clone`, ..) are fine. A rule of a trait of the
  module itself is read only there, so it may use the module's names.
- A rule cannot name `Self`: it is read in the impls of other types, where `Self` is another type.
  Name the type by the pattern, as `Wrapper<$t>: Marker` for the pattern `Wrapper<$t:ty>`.
- coinduction reads the pattern as a `macro_rules!` matcher. Repetitions (`$(..)*`) are not
  supported here: write one rule for each shape.

### Announced types

In a `#[decycle(flatten_bounds)]` module, each struct, enum or union with
[`#[announce]`](https://docs.rs/announce) carries its impls of the module's traits in its
announcement (`decycle::impls(..)`). Another `#[decycle(flatten_bounds)]` module brings them in with
`#[decycle] use path::Type;`, and follows each bound on the type through them, with the type's
parameters taken from the bound. This works across crates.

- The impls are read as their module writes them. A relative name in their bounds or in the
  arguments of their types and traits (a type or trait of that module, `Helper<T>`, or a name it
  imports, `Debug`) does not resolve in the module that reads them, so it is an error there. Write
  such names by their absolute paths (`::core::fmt::Debug`), or give the announcing module
  `module = path`: it then writes its own types and traits as `path::X`. Parameters, primitive
  types, and the types and traits of the prelude (`Box`, `Vec`, `Clone`, ..) are fine. So is
  `Self`: the module reading the impls puts in the type as its bound names it.
- Bring in every announced type that the cycle goes through. A bound on an announced type that the
  module does not `#[decycle] use` is left as written.
- The impls name each trait by the name its `#[decycle] use` path ends in, before any `as`
  (`use super::Count as Cnt;` announces `Count`). The module that reads them matches that name
  with its own traits, by their definitions' names or the names it gives them. An impl of a trait
  it does not work on is ignored, as a bound on such a trait is not followed anyway.
- A type announced outside a `#[decycle(flatten_bounds)]` module carries no impls, and its
  `#[decycle] use` is an error.

### What is left to rustc

These bounds are kept as written: a bound on another trait, a bound that no impl, rule or announced
type matches, a bound on an associated type (`T::Out`, `<T as Tr>::Out`), and a bound under two
`for<..>` (on the predicate and on the bound). rustc proves each of them. If one of them closes a
cycle, rustc reports `E0275`.

The engine never replaces a bound on a cycle without something that the cycle needs: the impl would
hold where it does not, and a body or a caller could pick another method, so the program would
compile and do something else. These are errors:

- An impl that the cycle goes through needs a bound that cannot be written in the other impls of
  the cycle: a bound on `T::Out` once `T` is a concrete type (`Leaf::Out` is ambiguous), on
  `Self::Out` of an impl with parameters (`Self` is another type there), or a lifetime bound on a
  lifetime of the cycle's `for<..>`. Write `<T as Trait>::Out`: such a bound is carried as
  written. An impl with no parameters states its own `Self::Out` bound as a fact with no
  parameters, which rustc checks there, so that one is left out of the other impls.
- A bound with an associated-type constraint (`Stmt<S>: Tr<A, Error = String>`) is followed as its
  trait bound. Off a cycle it stays as written, but on one the constraint would be lost. Leave it
  out: once the bound is replaced, rustc reads the associated type from the impl that proves it.
- A bound that names an associated type of a type on the impl's own cycle
  (`<Stmt<S> as Tr<A>>::Error: Into<String>`, with `Stmt<S>: Tr<A>` on the cycle). rustc must prove
  `Stmt<S>: Tr<A>` to read it, which needs the impl again (`E0275`). Leave it out, as above, or
  bound the type that the impl of `Stmt` gives it.

A bound under one `for<..>` (`for<'r> Sub<'r>: Tr<A>`, or `Leaf: for<'r> Tr<&'r u8>`) is followed
like any other. The lifetimes it binds are fixed names: `for<'r> Sub<'r>` matches
`impl<'a, A> Tr<A> for Sub<'a>`, but not `impl<A> Tr<A> for Sub<'static>`. A bound that the cycle
needs and that names one of them keeps the `for<..>` (`for<'r> &'r u8: Show`), with the lifetime
renamed in an impl that has one of that name (`for<'r1> &'r1 u8: Show` in
`impl<'r> .. for Sub<'r>`). A bound that such a bound states already is dropped (`&'r u8: Show`
beside `for<'r1> &'r1 u8: Show`): rustc finds the two ambiguous (`E0283`).

A trait or type spelled by a path (`crate::m::Size`) is the opt-out, as in the other engines. An
impl under `#[cfg(..)]` (also inside `#[cfg_attr(..)]`) takes part only where it exists. A bound
that comes back on a bigger type each time (`G<T>` needs `G<W<T>>`) is an error.

Limits:

- A bound is followed through the first impl of the module that matches it as written, in the
  order of the source (an impl under `#[cfg]` keeps its place), then through the rules, then
  through the impls of announced types. rustc may pick another impl, as with
  `impl<T: Marker> Tr for T` before `impl Tr for Wrap`.
- Two bounds of a rewritten impl that differ only in their lifetimes (`Sub<'a>: Clone` and
  `Sub<'static>: Clone`) are ambiguous to rustc (`E0283`), and dropping either changes what the
  impl needs. A cycle that reaches `impl<'a> .. for Sub<'a>` at `Sub<'static>` gives such a pair.
  Write the bound on the cycle under `for<'r>` (`for<'r> Sub<'r>: Tr`): a bound that one under
  `for<..>` states already is dropped.
- Traits are compared by their names. A trait of another crate with the name of a trait of the
  module is taken for it, in the rules and in the impls of announced types. And a trait that the
  announcing module brings in by a name that is neither its definition's name nor the reading
  module's name for it (a re-export, `pub use a::Count as Total;`) is not recognized: its impls are
  ignored.
- A cycle between the types of two modules, each bounded on the other, is not broken. Put such
  types in one module.
- The graph of one impl may hold at most 1000 obligations. An impl whose bounds reach more is an
  error at its self type.

### From a graph

For macro authors, `decycle::flatten_bounds::process_module_with_graph(module, &graph, &decycle)`
(features `api` and `flatten_bounds`) rewrites a module from a `decycle::analysis::Graph`, not
from its `#[decycle]` markers, as the other engines' `process_module_with_graph` do. So the module
may spell its traits and types by any path, as generated code does.

`decycle::analysis::analyze_announced(items, &traits, &announced)` builds that graph the way this
engine follows bounds. A bound on a listed trait goes to the node of each impl of `items` whose
header it reaches, and the first of them that it matches fills in that impl's predicates
(`Wrap<Stmt>: Tr` toward `impl<T: Tr> Tr for Wrap<T>` leads to `Stmt: Tr`). A bound that reaches no
impl is followed through the rules and the announced types of `announced`. What nothing matches
(`Stmt: Clone`) is a leaf, kept in the where clause of the node that needs it. Bounds that grow
without end, and more than 1000 obligations for one impl, are an error.

The where clause of an `in_module = false` node holds its leaves: an empty one says that it needs
nothing, and `None` that its leaves are not known. `analyze_announced` leaves it `None` where the
node's proof leaves something out (as above), or where the bound is more general than the impl it
reaches. A bound that reaches no impl with a node is followed through the impls of `items` with no
node (`impl<A: Tr, B: Tr> Tr for (A, B)`), then the rules and the announced types. A bound that
two impls of `items` match (one for each `#[cfg]`) is an error: the graph is built without
evaluating `#[cfg]`, so give it only the impls that exist.

The rewrite finds the impl of each `in_module = true` node by its whole header. Each bound of it on
a cycle of what that impl sees of the graph is replaced, where the impl writes it, by the premises
and leaves of the cycle and the bounds that leave it, as this engine does. The output is the module
without its markers, and these impls: nothing at run time. For a node on the cycle whose leaves are
not known, the rewrite reads what it needs from the impl of the module that proves it. It is an
error when the graph does not show all of it, or when no impl of the module proves the node. A
graph of `analyze_items` has `None` in every `in_module = false` node, so a cycle through
`Wrap<Stmt>: Tr` toward `impl<T: Tr + Clone> Tr for Wrap<T>` is an error there: the graph does not
show `Stmt: Clone`. A missing leaf is a compile error, never a wrong program.

`announced` is a `decycle::analysis::Announced`: the traits, with their rules, and the announced
types, with their impls. A macro of your own fetches them the way a `#[decycle(flatten_bounds)]`
module does. `fetch_announced(paths, end, rest)` emits the announce chain that fetches what `paths`
name and ends in your function-like proc macro `end`, with `rest` passed along. There,
`read_announced(input, own)` gives the data, checked as this engine checks it, and `rest`. The data
can be built by hand too (`Rule::parse` reads `decycle::rules(..)`).

```rust,ignore
use proc_macro::TokenStream;
use syn::parse_quote;

#[proc_macro_attribute]
pub fn my_engine(_: TokenStream, input: TokenStream) -> TokenStream {
    let module: syn::ItemMod = syn::parse(input).unwrap();
    // .. generate the impls of `module`, with `crate::ast::Size` spelled by its path ..
    decycle::analysis::fetch_announced(
        [parse_quote!(crate::defs::Size), parse_quote!(crate::trees::Tree)],
        parse_quote!(::my_macros::__my_end),
        quote::quote!(#module),
    )
    .into()
}

#[proc_macro]
pub fn __my_end(input: TokenStream) -> TokenStream {
    use decycle::analysis::{analyze_announced, read_announced, PathKey};
    let (announced, rest) = match read_announced(input.into(), Vec::new()) {
        Ok(read) => read,
        Err(e) => return e.to_compile_error().into(),
    };
    let module: syn::ItemMod = syn::parse2(rest).unwrap();
    let items = &module.content.as_ref().unwrap().1;
    let traits = [PathKey::new(parse_quote!(crate::ast::Size))].into();
    let decycle = parse_quote!(::decycle);
    match analyze_announced(items, &traits, &announced) {
        Ok(graph) => decycle::flatten_bounds::process_module_with_graph(module, &graph, &decycle)
            .into(),
        Err(e) => e.to_compile_error().into(),
    }
}
```

## Attribute Arguments

- **Module**:
  - `#[decycle::decycle(unroll_traits | wrap_types | flatten_bounds, module = path, recurse_level = N, support_infinite_cycle = true|false, decycle = path)]`
  - `unroll_traits`: use the default engine (see [Two algorithms](#two-algorithms)). Writing it is
    optional. Without the `unroll_traits` feature (see [Cargo features](#cargo-features)), a
    module that does not name another engine is an error.
  - `wrap_types`: use the `wrap_types` engine instead. It cannot be combined with `unroll_traits`,
    `recurse_level` or `support_infinite_cycle`. Its old name, `structural`, still works, with a
    deprecation warning.
  - `flatten_bounds`: use the flatten-bounds engine (see
    [The flatten-bounds engine](#the-flatten-bounds-engine)). It cannot be combined with
    `unroll_traits`, `wrap_types`, `recurse_level` or `support_infinite_cycle`. Without the
    `flatten_bounds` feature (see [Cargo features](#cargo-features)), it is an error.
  - `recurse_level`: the expansion depth (default 10, at least 1). `unroll_traits` only.
  - `support_infinite_cycle`: let recursion go past the floor (default `true`). `unroll_traits`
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
  - The module must be inline and must not be empty. The `unroll_traits` and `flatten_bounds`
    engines also need a `#[decycle]` trait or `use` in it (an error otherwise); the `wrap_types`
    engine leaves a module without one unchanged.
- **Naming cycle participants** (all engines):
  - A cycle participant is read only by the name the module gives it: bare, or with `self::`. This
    applies to the trait and self type of an impl, and to the trait and types of a bound. A trait
    or type written as another path (`impl crate::m::Eval for X`, `impl super::Eval for X`,
    `where crate::m::Term: Eval`) is the **opt-out**. It is left as written, so a cycle through it
    fails with `E0275`, which with the `unroll_traits` engine may name internal `…Ranked` traits.
    For bounds on wrapper types, see *Bounds on wrapper types* above.
  - With `module`, the `unroll_traits` engine reports such a cycle itself when it is sure of it: a bound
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
    first and compiles.
- **Trait** (outside a module):
  - `#[decycle::decycle(decycle = path)]` announces the trait with
    [`#[announce]`](https://docs.rs/announce)
    (`#[announce(announce = path::announce, allow_std_prelude = true)]`), so that `#[decycle] use`
    can bring it into a module from any crate. Paths in the trait must be absolute (`crate::..`,
    `::krate::..`), except std prelude names (`Vec`, `Option`, `Clone`). For announce's own
    options, write `#[decycle::announce::announce(announce = ::decycle::announce, ..)]` instead.
  - `decycle::check` (optional, an option of `#[announce]`) rejects at the trait definition what a
    module cannot accept: `async fn`, return-position `impl Trait`, and defaulted generics.
    `decycle::check(wrap_types)` allows defaulted generics (`structural` is its old name, and
    `decycle::check(unroll_traits)` is the same as `decycle::check`).
  - `meta = decycle::rules((<pattern>) => { <predicates> }, ...)` (an option of `#[announce]`):
    the rules of the trait, which the flatten-bounds engine follows a bound through (see
    [Rules](#rules)). The other engines ignore them.
- **Announced types** (in a `#[decycle(flatten_bounds)]` module):
  - A struct, enum or union with `#[announce]` carries its impls of the module's traits. Another
    `#[decycle(flatten_bounds)]` module brings them in with `#[decycle] use path::Type;` (see
    [Announced types](#announced-types)).

## Contributing

Contributions are welcome. Please open an issue or PR.

## License

MIT
