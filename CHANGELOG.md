# Changelog

Notable changes, following [Keep a Changelog](https://keepachangelog.com/) and
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Changed

- **Breaking, ranked: a run past the floor that would find no re-entry fn is a compile error.** A
  premise that decycle cannot carry to another impl (one naming a lifetime or a const parameter of
  that impl, a projection such as `T::Out`, or an opt-out bound by path) still leaves that impl's
  registration out. Where a descent through the module's bounds can then reach the floor with no
  frame registering the fn, decycle now reports the bound, with what to add:

  ```text
  error: decycle: past the floor, a call here finds no re-entry fn and panics: this impl does not state `crate::m::Leaf: Loop`, which proving this bound needs, so it cannot register the re-entry fn
           = help: add `crate::m::Leaf: Loop` to this impl's `where` clause, or set `support_infinite_cycle = false` to stop at a fixed depth (`recurse_level`)
  ```

  Such a program used to compile, and panicked once a call went past the floor there. The check
  reads the bounds, not the calls, so it also rejects a module whose calls never go past the floor
  on such a descent. A module with an opt-out premise that used to compile can now fail this way:
  add the premise the error names, or set `support_infinite_cycle = false` if its calls stay above
  the floor (`tests/module_path_opt_out.rs` does this for `past_the_floor`).

- **Ranked: a qualified call of another member's method that names an associated type goes to the
  public trait** (see **Fixed**). Its result is the member's own type then, no longer the ranked
  twin's opaque one. So:
  - a conversion that rustc inferred from the trait's bound on the opaque type may need its target
    named: `<Stmt<S> as Tr<A>>::run(a, d).map_err(Into::into)?` becomes `.map_err(String::from)?`
    (`E0283`: the member's own `String` has many `Into` targets). The structural engine has always
    worked this way;
  - in a body that makes such a call, a qualified path on the same member and trait names the public
    trait's type. If the body also annotates a method call's result with it
    (`let r: Result<u32, <Stmt as Tr<A>>::Error> = s.run(a, d)`, where `s.run` stays ranked), the
    two differ (`E0308`). Annotate the qualified call instead, or call the method by its qualified
    path;
  - in an impl whose bodies make such a call, the associated types and signatures name the public
    trait's type too. A body of the same impl that returns a method call's result as `Self::Error`
    (`s.run(a, d)` with `type Error = <Stmt as Tr<A>>::Error`) then fails with `E0308`. Call the
    method by its qualified path there.

### Fixed

- **Ranked: a `for<..>` premise reaches the impls of a cycle that name their parameters
  differently.** Take `impl<A> Parse<A> for Group where for<'x> &'x A: Debug` on a cycle with
  `impl<B> Parse<B> for Stmt where Group: Parse<B>`. `Stmt`'s impl did not get the premise (as
  `for<'x> &'x B: Debug`), so its frames could not register `Group`'s re-entry fn, and a run past
  the floor panicked ("re-entry fn not registered"). It worked only when the parameters had the
  same name. Now a `for<..>` premise follows the cycle's bounds like any other, with its binder
  renamed apart from the receiving impl's lifetimes where needed. That holds also when the
  parameter stands for a type with the receiving impl's own lifetime: with
  `impl<'x> Parse<&'x str> for Stmt where Group: Parse<&'x str>`, `Stmt` gets the premise as
  `for<'y> &'y &'x str: Debug`, the binder renamed. Before, it got nothing, and the new error (see
  **Changed**) suggested `for<'x> &'x &'x str: Debug`, whose `'x` shadows the impl's (`E0496`).
  The error renames such a binder too now. A bound on `Self` (`Self: Send`) is carried too, as a
  bound on the reached impl's self type.
- **Ranked: a generic impl may spell out an associated type in a signature.** With
  `trait Mk<P> { type Out; fn mk(p: &P) -> Result<Self, Self::Out>; }`, the impl
  `impl<P> Mk<P> for A where B: Mk<P>`, with `type Out = i64` and
  `fn mk(p: &P) -> Result<Self, i64>`, failed with `E0053` and `E0308` (expected
  `<A as MkRanked…<…, P>>::Out`, found `i64`). The public impl forwards to the ranked twin and
  takes its associated types from it, through a `where` clause that names `P`. There rustc does not
  see that the twin's `Out` is `i64`, so the impl's own signature did not match the trait's. Now the
  public impl uses the trait's signature. The same held for a generic self type
  (`impl<S> Vis for A<S>`), and for an associated type that the trait bounds
  (`type Error: Into<String>`) or a bound fixes (`B: Tr<A, Error = String>`). An impl without
  generic parameters was not affected. A `for<'a>` in the trait's signature is renamed apart from
  the impl's lifetimes. Where the trait's signature would mean something else in the impl, the
  impl's own signature is used, as before: when the impl declares a parameter named like an item
  the signature names (`impl<Q> Eval for A<Q>` with `fn eval(&self, q: &Q)`, where the trait's `Q`
  is a struct), and when a method without `&self` elides its output lifetime and a trait argument
  brings a lifetime into its inputs (`fn pick(p: P, q: &u8) -> &u8` with `P = &'a str`).
- **Ranked: a bound that names a cycle member by a path is the opt-out in every pass.** The engine
  read the type of a bound in two ways: some passes by its last segment, others by its bare name.
  They disagreed on a member the module does not declare. With `use crate::p1::{A, B};` in the
  module, `impl Ts for A where crate::p1::B: Ts` was ranked as an edge, but `B`'s premises did not
  reach `A` along it. So `A`'s frames could not register `B`'s re-entry fn, and a run past the floor
  panicked ("re-entry fn not registered"), also at the default `recurse_level`. Now one test reads
  the type of a bound by its bare or `self::` name only, in every pass. So `crate::p1::B` is the
  opt-out, as documented, and a cycle through it fails to compile (`E0275`). Write `B: Ts` to keep
  it in the cycle. An imported type whose impl does not lead back may still be bounded by its path:
  it is a premise on the public trait, and a body calls it by the trait's path.
  - A type the module implements but does not declare is read the same way. With
    `impl<T: Loop> Loop for Vec<T>` in the module, `::std::vec::Vec<u8>: Loop` is a premise now,
    not an edge. It still fails, with `E0277` (on `u8`) at the bound: the module's impl for `Vec<T>`
    is ranked, and `u8` is outside the module. It used to be ranked by its last segment, which gave
    the same `E0277` at the default `recurse_level`, and a panic past the floor at
    `recurse_level = 1`. Write `Vec<u8>`, which is a cycle member.
- **Ranked: a qualified call on a type outside the cycle reaches the public trait.** In
  `impl<A, S> Tr<A> for Expr<S> where Leaf: Tr<A>, Stmt<S>: Tr<A>`, with `Leaf`'s impls outside the
  module, the body's `<Leaf as Tr<A>>::run(a, 0)` went to the ranked twin, which `Leaf` has no impl
  of (`E0277` on `Leaf: TrRanked…`). Now a qualified path whose type is not a cycle member, by the
  test above, is left on the public trait, as the premise `Leaf: Tr<A>` is. So is an associated
  type (`<Leaf as Tr<A>>::Error`), and a member named by its path (`<crate::m::B as Tr<A>>::run`).
  A member spelled `self::B` is the member, as `B` is, so `<self::B as Tr<A>>::run` stays on the
  ranked twin and keeps the depth limit of `support_infinite_cycle = false`.
  A call that names no type (`Tr::<A>::run(a, 0)`) and a method call still go to the ranked twin:
  decycle cannot tell from the syntax whether they are calls on a member. Name the type there, or
  the trait by its path.
- **Ranked: a bound on a wrapper the module implements asks of the members only what the
  wrapper's impl needs.** Take `impl<T, X, Y> Size<T> for (X, Y)`, which needs nothing of its
  elements, and `impl<T> Size<T> for Expr where (Term, u8): Size<T>`, on a cycle with
  `impl<T> Size<T> for Term where Expr: Size<T>, T: Clone`. The engine kept the bound on the pair,
  but also read it as the bound `Term: Size<T>`. So `Expr`'s impl took `Term`'s `T: Clone`, and
  `Expr.size(&Bare, 5)` failed with `E0277` (`Bare: Clone`), though the program compiles without
  decycle. Now a member inside such a wrapper is bounded only as the wrapper's impl bounds it: not
  at all for `impl<T, X, Y>`, `Term: Size<T>` for `impl<T, X: Size<T>, Y>`, and `Term: Other<T>`
  for `impl<T, X: Other<T>, Y>`. The last used to be read as `Term: Size<T>` too, and failed to
  compile. When decycle cannot read what the impl needs of a member, every member inside the
  wrapper is bounded, as before. So is a member that a body calls itself (`B.step(n)` beside
  `(Leaf, B): Loop`), as Rust needs `B: Loop` there.
- **A premise is copied by parameter name only where the cycle maps the parameter to itself.**
  Take `impl<T> Tr for A<T> where B<u8>: Tr, T: Clone`, `impl Tr for B<u8>`, and
  `impl<T> Tr for B<(T, u16)> where A<u16>: Tr`. The last one reaches `A<u16>`, so it needs
  `u16: Clone`. Both engines also copied `A`'s `T: Clone` to it, since it names a parameter `T`
  too, though its `T` is not `A`'s. So `B::<(Bare, u16)>(PhantomData).f(3)` failed with `E0599`
  (`Bare: Clone` is not satisfied), though the program compiles without decycle. Now a premise is
  copied as written only along bounds that map each parameter it names to the parameter of the
  same name. Otherwise it is carried along the bounds with the parameters mapped, as before. Giving
  the parameters different names was the workaround.
- **Ranked: a bound on a named wrapper the module implements gives its other parts premises.**
  Take `impl<A, T: Tr<A>, P: Tr<A>> Tr<A> for Pair<T, P>` in the module, and
  `impl<A> Tr<A> for List where Pair<Item, crate::other::Sep>: Tr<A>`, where `Sep` implements
  `Tr<u8>` only. A wrapper that the module implements has a ranked impl, so the engine kept the
  bound as written, but unlike a tuple it added no premise for the parts outside the cycle. The
  module failed with `E0277` (`Sep: Tr<A>`), and writing `crate::other::Sep: Tr<A>` by hand was the
  workaround. Now `List`'s impl gets what the wrapper's impl needs of those parts, as for a tuple.
  A part that the module implements too is read through its own impl
  (`Pair<Group<Open, Item, Close>, Sep>` gives `Open`, `Close` and `Sep`), also inside a tuple
  (`(Pair<Item, Sep>, u8)`). Under a `for<..>` binder only the wrapper's own parts get premises,
  and a part that is a projection (`<H as Delims>::Open`) gets none: the ranked engine cannot rank
  a call through either, so those still fail with `E0277`.
- **Ranked: a wrapper the module implements passes on its members' premises.** Take
  `impl<T, X: Size<T>> Size<T> for Keep<X>` and `impl<T> Size<T> for Expr where Keep<Term>: Size<T>`
  in the module, on a cycle with `impl<T> Size<T> for Term where Expr: Size<T>, T: Clone`. Premise
  sharing stopped at `Keep`'s impl, whose bound on `X` names no particular impl. So `Expr`'s impl
  did not get `Term`'s `T: Clone`, and the module failed with `E0277` (`T: Clone`). The structural
  engine compiled it, and writing `T: Clone` on `Expr` was the workaround. Now the bounds a reached
  impl puts on its own parameters are followed in the terms of the bound that reaches it
  (`Term: Size<T>` here), also through another trait (`impl<T, X: Other<T>> Size<T> for Via<X>`),
  a wrapper inside a wrapper, or a tuple the module implements. They only carry premises: such a
  bound is never added to the impl. With the fix above, the generic issue shape
  (`Pair<Item<S>, Sep>: Tr<A>`, where `Item`'s impl needs `Leaf: Tr<A>`) compiles without any
  premise written by hand.
- **Ranked: a cycle through a wrapper under `for<..>` runs past the floor.** With
  `impl<'x, A, X: Tr<A>> Tr<A> for &'x X` and
  `impl<A, T: Tr<A>, O: Tr<A>, C: Tr<A>> Tr<A> for Group<T, O, C>` in the module,
  `impl<A> Tr<A> for List where for<'r> Group<&'r Item, &'r Open, &'r Close>: Tr<A>` (with
  `Open: Tr<A>, Close: Tr<A>` written by hand) registered only the fn of the group. The types below
  it (`&'r Item`, `Item`, `&'r Open`, `&'r Close`) have frames of `impl for &'x X`, which register
  nothing, so a run past the floor panicked. Now the frame naming a wrapper under a binder registers
  the types below it, as it did without a binder.
- **Ranked: a cycle through a bound more general than the impl it reaches runs past the floor.**
  Take `impl<V> Tr<V> for X where A: Tr<V>`, `impl<V> Tr<V> for A where B: Tr<V>` and
  `impl<T> Tr<(T, u8)> for B where X: Tr<(T, u8)>`. `B` implements `Tr<V>` only when `V` is a pair,
  so neither `X`'s frames nor `A`'s can register the re-entry fn of the member they call. A run past
  the floor panicked ("re-entry fn not registered"), at the default `recurse_level` too. Now a frame
  also registers what its bounds reach further down the cycle, where the frame that calls it
  cannot: here `B`'s frames register `A`'s fn, at `(T, u8)`. Where no frame above the floor can, the
  build fails instead: here at `recurse_level = 1` and `2`, with a note that from
  `recurse_level = 3` on a frame that registers it always comes first. With two members
  (`impl<V> Tr<Vec<V>> for A`) it runs at the default level, and fails to build at
  `recurse_level = 1`, where it used to panic.
- **Ranked: the check for a floor that no frame registers follows every call.** The check added
  above ("a run past the floor that would find no re-entry fn is a compile error") followed only
  the cyclic bounds as written. It missed a call on `Self` (through the rank-lowered `Self`
  bound), the types below a wrapper the module implements, a supertrait's method called on another
  member (`a.base()` through `A: Eval` with `trait Eval: Base`), a frame that registered the impl
  at another instantiation than the floor's, and a public call at a wrapper that a bound names
  (`Tr::f(&Box::new(expr))` with `impl<T: Tr> Tr for Box<T>` and `Box<Expr>: Tr`). Such programs
  compiled, and panicked past the floor. Now each of these is followed, with the types the descent
  fixes, and the build fails with such an error where no frame registers the fn first. Three
  changes make more of them run instead:
  - an impl whose ranked frames cannot register their own fn (a side bound its chain needs cannot
    be copied to it) registers it in its public impl, on entry. So a descent of calls on `Self`
    from there finds it;
  - the public impl of an impl with a bare-param cyclic bound (`impl<T: Tr> Tr for Box<T>`)
    registers, besides its own fn, that of the parameter (`T: Tr`), which it can name. So a call at
    `Box<Expr>` finds `Expr`'s fn at a floor one rank down, at any `recurse_level` and at a type no
    bound names too. A floor further down, below wrapper frames only, is the error above: at
    `recurse_level = 2` for a call at `Option<Box<Expr>>`, with a note of the level from which a
    frame of a member comes first;
  - a frame registers the types further down the cycle that its chain reaches and another frame
    needs, as in the entry above. With `impl Eval for Expr where Term: Size<Leaf>` and
    `impl<T> Size<T> for Term where Expr: Eval, T::Out: Clone`, `Expr` cannot register
    `Term<Leaf>` (`T::Out: Clone` is not copied to it), and a frame of `Term<T>` registers only
    `Term<T>`. Now the frames of `Term<T>` also register `Term<Leaf>`.

  decycle reads a call on `Self` from the body. A call is on `Self` when its receiver is `self`
  (also behind `*`, `&` or `&mut`, or through a local bound to it), a value of the impl's own type
  (`Self(..)`, `A(x)`), or when its qualified type or first argument is. A call on another member
  (`B.step(n)`, `<B as Tr>::f(b)`) or on a closure's parameter goes down a bound: the three-member
  cycle of the entry above, with `A`'s body calling `b.count()` on its `B` fields, runs. A call on a
  field of `self`, one that names no type, or one inside a macro whose expansion decycle cannot see
  may be on `Self`, and an error it leads to points at the call and asks for its qualified path. One
  call of the cycle's methods either calls `Self` or goes down a bound, never both. Cycles whose
  frames all register what they call emit the same code as before.
- **Ranked: a body sees another member's associated types through a qualified path.** Take
  `trait Tr<A> { type Error: Into<String>; fn run(a: &A, d: u32) -> Result<Self, Self::Error>; }`
  and `impl<A, S> Tr<A> for Expr<S> where Stmt<S>: Tr<A>`, whose `Error` is the same type as
  `Stmt`'s. The body's `<Stmt<S> as Tr<A>>::run(a, d - 1)?` failed with `E0277` ("`?` couldn't
  convert the error"). The call went to the ranked twin, where `Stmt`'s `Error` is opaque: rustc
  knows only the trait's bound on it. Calling through the trait's path
  (`<Stmt<S> as crate::Tr<A>>::run`) was the workaround. Now a qualified call on a member, of a
  method whose signature names an associated type, goes to the public trait, also across traits.
  There the type is the member's own. Such a call enters the cycle again from the top, so it never
  reaches the floor. The qualified paths around it on the same member and trait go there too, so
  that they name the type it returns: in its body
  (`let r: Result<Stmt<S>, <Stmt<S> as Tr<A>>::Error> = <Stmt<S> as Tr<A>>::run(..)`), and in the
  impl's associated types and signatures (`type Error = <Stmt as Tr<A>>::Error;` for a body that
  returns the call's result). Everything else stays on the ranked twin, as before: a call that names
  no associated type, a qualified path on a member that no such call names, and a call on `Self` or
  on a member whose impl bounds a bare parameter (`impl<T: Tr<A>> Tr<A> for Wrap<T>`), whose public
  impl the ranked copy cannot prove. A method call (`Stmt(..).run(a, d)`) and a call through the
  type (`Stmt::<S>::run(a, d)`) also stay on the ranked twin: decycle cannot tell from the syntax
  which trait they call. Write the qualified path there, or the trait's path for a call on `Self`
  (`<Self as crate::Tr<A>>::run`). See **Changed** for what this changes.
- **A bound on a cycle member's associated type is a decycle error, on both engines.** Take
  `trait Tr<A> { type Error; .. }` and
  `impl<A, S> Tr<A> for Expr<S> where Stmt<S>: Tr<A>, <Stmt<S> as Tr<A>>::Error: Into<String>`, on
  a cycle with `impl<A, S> Tr<A> for Stmt<S> where Expr<S>: Tr<A>`. To prove the bound, rustc
  normalizes the projection through `Stmt`'s impl, which leads back to it, so both engines failed
  with `E0275`, naming generated items. The ranked engine also gave `E0576` for the bare spelling,
  and on nightly it did not finish. No engine can prove such a bound, so decycle now reports it at
  the bound, with the two ways to write it:

  ```text
  error: decycle: this bound names `<Stmt<S> as Tr<A>>::Error`, an associated type of `Stmt`, whose impl of `Tr` leads back to this impl (`Expr` → `Stmt` → `Expr`): rustc cannot prove such a bound (E0275)
           = help: bound the associated type on the trait (`type Error: Into<String>;`), or give its type in the bound on the member (`Stmt<S>: Tr<A, Error = String>`)
  ```

  This holds for the trait named by its path (`<Stmt<S> as crate::Tr<A>>::Error`), for the
  projection in a bound's argument (`String: From<<Stmt<S> as Tr<A>>::Error>`), and for a bound on
  the impl's own associated type (`Self::Error: Into<String>`), which fails without decycle too.
  A projection is read against each impl of the module whose header may be its (the header and
  `<M as Tr<..>>` match, one as an instance of the other), so a bound on `<Stmt as Tr<u16>>::Error`
  beside an `impl Tr<u16> for Stmt` that does not lead back is left as written, though
  `impl Tr<u8> for Stmt` does. After the errors, the module is emitted without its cyclic bounds,
  so no `E0275` follows them.
- **A type passed as a `macro_rules!` fragment is read as the same tokens written out.** A `$t:ty`
  fragment reaches the module as an invisible group around the type, and the engines read the group
  as a type with no head. On the ranked engine, with `$t` = `Pair<Item, Sep>` and
  `impl<A, T: Tr<A>, P: Tr<A>> Tr<A> for Pair<T, P>` in the module, `where $t: Tr<A>` gave the part
  outside the cycle no premise, and the module failed with `E0277` (`Sep: Tr<A>`). With `$t` =
  `Tag<Term>` and `impl<T, X> Size<T> for Tag<X>`, which needs nothing of `Term`, the bound was read
  as `Term: Size<T>` too, so the impl naming it took `Term`'s side bounds and a caller failed with
  `E0277`. On the structural engine, a bound on a member as a fragment was dropped from the body, so
  a call that only that bound pins failed with `E0282`. On both engines, an impl whose self type was
  a fragment was not taken over (`E0275`). Now both engines take the invisible groups and
  parentheses off each type in an impl's header first. A group around `dyn ..` or `impl ..` stays,
  and the ranked engine's test of a bound sees through it. Behind `&` or a raw pointer, anywhere in
  the impl, it becomes parentheses: rustc did not read the group as delimiting the `+` of
  `&'static $t` with `$t` = `dyn Fn(u8) -> u8 + Send + Sync` in the impl the engines emit, and both
  failed with "ambiguous `+` in a type".

## [0.9.2] — 2027-01-02

### Added

- **`decycle::analysis`: the obligation graph of a set of impls, for macro authors** (behind the
  `api` feature). `analyze_items(items, &traits, peel)` takes impls, a set of trait paths, and a
  `peel` closure (`impl FnMut(&syn::Type) -> Vec<syn::Type>`), and returns a `Graph` (a
  `safegraph::VecGraph`; `analysis::safegraph` is re-exported to read it). Its nodes are
  `ObligationNode`s, each with `in_module` (`true` for an impl of the module, `false` for a bound),
  `generics`, `ty` (a `syn::Type`), `trait_path` and `binder` (the `for<..>` of the bound a node
  with `in_module = false` comes from). Its edges carry no data.
  - A node with `in_module = true` for each impl of a listed trait, one per impl: the impl's header
    as written. The where clause of its `generics` holds only the predicates that are not part of
    the cycle (its premises). Two impls of one trait for one type (`Tr<Vec<T>>` and `Tr<Option<U>>`
    for `A`) are two nodes, each with its own premises.
  - Nodes with `in_module = false` for each where bound that reaches an `in_module = true` node. The
    bound is peeled into a chain, one `in_module = false` node per part, each with the bound's trait
    as written (associated-type constraints like `Out = u8` kept) and the impl's generics:
    `Vec<Box<Stmt<S>>>: Parse<A>` gives `Vec<Box<Stmt<S>>>: Parse<A>` -> `Box<Stmt<S>>: Parse<A>` ->
    `Stmt<S>: Parse<A>` -> the node of the `Stmt` impl. Within one impl, one obligation (binder,
    type and trait) is at most one `in_module = false` node.
  - An `in_module = false` node is trimmed when an edge to an `in_module = true` node says the same:
    when it reaches exactly one `in_module = true` node, its type and trait are that impl's, token
    for token, and nothing peeled below it reaches anything. The edges into it go to the
    `in_module = true` node instead. So `Stmt: Tr` toward `impl Tr for Stmt` is an edge between two
    `in_module = true` nodes, `Box<Stmt>: Tr` is one `in_module = false` node with an edge to the
    node of the `Stmt` impl, and `impl<T> Tr for List<T> where List<T>: Tr` has an edge to itself. A
    bound spelled otherwise is kept, even when it means the same: `Stmt<S>: Parse<A>` toward
    `impl<S2, A2> Parse<A2> for Stmt<S2>`, `Stmt: Tr<Out = u8>`, or a part `Self`. So is one that
    reaches two `in_module = true` nodes. A kept `in_module = false` node can still have the whole
    header of an `in_module = true` node (`Wrap<Stmt>: Tr`, which reaches `impl Tr for Wrap<Stmt>`
    and, through `Stmt`, `impl Tr for Stmt`), so a node's `in_module`, not its header, says whether
    it is an impl.
  - A bound under one `for<..>`, on the predicate (`for<'r> Sub<'r>: Tr<A>`) or on the bound
    (`Leaf: for<'r> Tr<&'r u8>`), is matched like any other, its lifetimes read as fixed names:
    `for<'r> Sub<'r>` reaches `impl<'r, A> Tr<A> for Sub<'r>`, but not
    `impl<A> Tr<A> for Sub<'static>`. So a cycle through a type that borrows
    (`impl<A> Tr<A> for List where for<'r> Sub<'r>: Tr<A>`) is a cycle. Each of the bound's
    `in_module = false` nodes, its peeled parts too, holds the `for<..>` in `binder`, which
    `process_module_with_graph` writes back on the predicate. None of them is trimmed: trimmed, it
    would be written back without its binder (`E0261`). A bound with a `for<..>` on both the
    predicate and the bound (`E0316` in rustc) is a premise.
  - `peel` decides the parts: given a type, it returns the types inside it to look at next.
    `peel_generic_args(&syn::Type) -> Vec<syn::Type>` gives the path types in the generic arguments
    of a path (`Vec<Box<Stmt>>` gives `Box<Stmt>`), and in any other type itself
    (`[Box<Value<S>>; 2]` gives `Box<Value<S>>`, `(Stmt<S>, Leaf)` gives `Stmt<S>` and `Leaf`,
    `<Wrap<Stmt> as Proj>::Y` gives `Wrap<Stmt>`), so every path type inside a type is looked at. A
    closure can peel less (only `Box`, say) or name other types. A type it gives again within one
    bound is the same candidate, peeled once, and an edge back to itself or to a candidate above it
    on the way down is dropped, so a `peel` that gives its input back, or goes round in a circle,
    ends and makes no loop of its own. It should return parts of its input: one that keeps
    returning new, larger types never ends.
  - A part reaches an `in_module = true` node when it is a path type, its path equals the node's
    type, the traits are equal, and the two unify: one substitution of both impls' generic
    parameters (type, const and lifetime), renamed apart first, makes the part and the bound's
    trait the node's header, with an occurs check. So `A: Tr<V>` reaches both impls of `Tr` for `A`
    above, and `Stmt<S, u8>: Tr<A>` reaches `impl<T, B> Tr<Vec<B>> for Stmt<u16, T>` (`S = u16`,
    `T = u8`, `A = Vec<B>`), though neither side alone can be made the other. References,
    pointers, slices, arrays and tuples are taken apart; any other type (`_`, `impl Trait`,
    `dyn Trait`, a qualified path, a projection) unifies only with one spelled alike that names no
    parameter, and a macro with nothing. `'_` and an elided lifetime unify with any lifetime.
    When the two traits have another number of type and const arguments, only the first ones, which
    both have, are compared, since defaults can only be a trait's last parameters: `Stmt: Tr`
    reaches `impl Tr<u8> for Stmt` (`trait Tr<A = u8>`), and `Expr: Tr<u16>` reaches
    `impl Tr for Expr`.
    `Self` in a bound is the impl's own type, wherever it is, and the bound's nodes hold that type
    in its place: in `impl Tr<Stmt> for Expr`, `Stmt: Tr<Self>` is `Stmt: Tr<Expr>`, `Wrap<Self>`
    is `Wrap<Expr>` (which reaches `impl Tr for Wrap<Expr>`), and a whole `Self: TrB` is
    `Expr: TrB`, a candidate like any other. A `Self` in a target's trait arguments is that
    target's type (`impl Tr<Self> for Stmt` is `Stmt: Tr<Stmt>`). The `Self` of a projection
    (`Self::Out`) is left as written. When the impl's type leaves a lifetime out (`Sub<'_>`,
    `Leaf<&u8>`), `Self` is read as that type with the lifetime named (`Sub<'__decycle_self_0>`),
    and the nodes keep `Self`: a where clause cannot have `'_` or a bare `&`. Such a part is never
    trimmed (`Self: Tr` stays a node of its own).
  - A bound on any type takes part, not only one on a path: on an array
    (`[Box<Value<S>>; 2]: Parse<A>`), a tuple (`(Stmt<S>, Leaf): Parse<A>`), a reference
    (`&Stmt: Tr`) or a qualified path (`<Wrap<Stmt> as Proj>::Y: Tr`). Such a type reaches no
    `in_module = true` node itself, but it is peeled, and when a part reaches one, the bound is an
    `in_module = false` node, not a premise. So a cycle through such a bound, with the trait spelled
    by path as a derive writes it, no longer overflows (`E0275`). A custom `peel` gets these types
    too: one that knows that `<Alias as Proj>::Y` is `Stmt` can give `Stmt`.

  Paths are compared as `PathKey`s: by segment names, without generic arguments. No prefix is
  trimmed, so `self::Stmt` and `Stmt` are two different types. `PathKey` is `#[repr(transparent)]`
  over `syn::Path`, with `from_ref`, `from_mut`, `AsRef` and `AsMut`, and displays as its path is
  written (`crate::m::Tr<A>`, not `crate :: m :: Tr < A >`), as do the paths in the messages of
  `process_module_with_graph`. Spelling decides nothing else,
  so `crate::other::Stmt` is not `Stmt`, and a type that implements two listed traits has two
  `in_module = true` nodes: a cycle needs the same pairs to come back. A type parameter and a
  projection (`T::Out`, `Self::Out`) reach no node, though their parts are peeled. An impl for
  one of its own type parameters (`impl<T> Tr for T`) or for a type that is not a path
  (`impl Tr for &T`) is no node, so the `ty` of an `in_module = true` node is always a path type.
- **`ranked::process_module_with_graph` and `structural::process_module_with_graph`** solve the
  cycle a `Graph` describes, not the one the module's spelling describes, so a module may spell
  its traits by path. The impl of each `in_module = true` node, found by its whole header (generic
  parameters, self type and trait), gets its trait spelled bare, and its self type too when that is
  written `self::X` (node types in their arguments too). Its where clause is replaced by the node's
  premises and one bound for each node the impl's node has an edge to: an `in_module = false`
  node's bound as written, or an `in_module = true` node's self type and trait as written
  (`analyze_items` makes such an edge only for a bound spelled as them, and a hand-built graph
  should too). Each bound has the trait spelled bare, and each node type written `self::X` spelled
  bare wherever it is in it (`[Box<self::Value<S>>; 2]` is written `[Box<Value<S>>; 2]`); nothing
  is put in or taken out. A `Self` in a bound is written as the impl's type (`Box<Self>: Tr` in
  `impl Tr for List` is `Box<List>: Tr`), so the ranked engine takes a cycle through `Box<Self>`,
  on which it overflows in a plain module. So is a `Self` in a header's trait arguments
  (`impl Tr<Stmt> for Stmt`). When the impl's type leaves a lifetime out (`Sub<'_>`), that
  lifetime is named in the header first (`impl<'__decycle_self_0> Tr for Sub<'__decycle_self_0>`),
  since a where clause cannot have `'_`. Each bound is located at the `where` of the impl it is
  written into (its self type when it has none), so a diagnostic about it points into that impl,
  not at the impl whose header it was copied from. Only nodes with `in_module = true` are matched to
  impls, since an `in_module = false` node can have the same header. The impl's own where clause is
  not read. An impl of the module for a type that is not a path (`(X, Y)`, `&'x X`) is no node, but
  when its trait is a node's, that trait is spelled bare too, so the engines read the wrapper as in
  a plain module. Then the plain engine runs.

  A node type is spelled by its last segment only when it is written bare or `self::X`. Any other
  path is left as written, in the header and in every bound: where a path leads cannot be seen from
  inside the module, so it is not guessed. So `impl Tr for crate::other::Leaf` stays an impl for
  `crate::other::Leaf` even in a module with a `Leaf` of its own, and `crate::ast::Expr` stays so
  even in `mod ast`. The engines read a type spelled by path as no cycle member and emit its impl
  as written: right off a cycle, and for a wrapper on one (`::std::boxed::Box<T>`). An impl on a
  cycle of the graph whose self type is spelled by a path is a compile error at that self type,
  which says to spell the module's own types bare or `self::X`; left to the engines, the cycle
  would overflow (`E0275`).

  A node's trait, and the trait of each bound written, must be routed by its last segment
  (`#[decycle] trait` or `#[decycle] use`), and that name must be the trait. A trait spelled bare
  or `self::Tr` is spelled by that name already. Any other path must be routed by a
  `#[decycle] use` of the same path (`#[decycle] use ::syan::Parse;` for `::syan::Parse<A>`), or by
  a `#[decycle] use` under another name, such as a trampoline announced with `macro_name`
  (`#[decycle] use ::syan::__tramp_Parse as Parse;`). The trampoline is taken for any trait of that
  name, spelled by its own path or by a re-export, since which trait it leads to cannot be seen
  from the module, unless the module declares a trait of that name itself, or a `use` without
  `#[decycle]` binds the name to another path (`use crate::a::Tr;` for the trait `crate::b::Tr`):
  the name then means that other trait. A glob `use` is not seen. A path to the module's own trait
  through the crate (`crate::ast::Tr` in `mod ast`) is not taken for it: spell it `Tr` or
  `self::Tr`. Otherwise it is a compile error that says so, which does not suggest a
  `#[decycle] use` of the trait's own path (the ranked engine finds no macro there when the
  trampoline has another name); two node traits with one last segment are a compile error too.

  Other limits: two node types spelled bare with one last segment (`Stmt` and `self::Stmt`), and a
  bare spelling that would name a type parameter of the impl it is written into, are compile
  errors. Premises are copied as written. A bound on a type parameter is copied as written too, so
  one that spells a node's trait by path (`impl<T: crate::m::Tr> crate::m::Tr for Wrap<T>`) is read
  as an opt-out, and the ranked engine fails with `E0275`; spell such a bound bare (`T: Tr`). The
  engines read the cycle from the node types a bound names, so a bound on a projection that names
  none (`<Alias as Proj>::Y: Tr`, with `Y = Stmt`) is no cycle bound to them, even when a custom
  `peel` puts it in the graph (`E0275`); `<Wrap<Stmt> as Proj>::Y: Tr` works. Impls with one header
  (one per `#[cfg]`, say) are one node each, and take the nodes of that header in order; two or
  more such nodes and another number of such impls are a compile error, and so is an
  `in_module = true` node whose header no impl has (one changed after the graph was built, say). A
  malformed hand-built graph (a node with an empty type or trait, an `in_module = true` node whose
  type is not a path, a node written as a bound that does not parse as a where predicate) is a
  compile error too. Each such error comes with the module as given, its `#[decycle]` markers
  taken, so code that uses the module's items gets no follow-on `E0432`. The nodes' impls keep only
  their premises there, so the cycle does not overflow (`E0275`) on top. There is no
  `module = path` form.

### Fixed

- **`ranked::process_module`, `ranked::process_module_at` and `process_module_with_graph` reject
  `recurse_level = 0`**, with the error the attribute gives ("recurse_level must be at least 1").
  Only the attribute checked it, so a wrapper macro that passed 0 got a module that compiled and
  panicked at run time, at the floor. The error now comes with the module as given (its markers
  taken), and its hint is part of the message.

## [0.9.1] — 2026-12-27

### Fixed

- **Structural: a premise or a signature may project through a type parameter that is bounded
  inline.** With `impl<A, H: Delims> Tr<A> for List<H> where <H as Delims>::Open: Tr<A>`, the
  method failed at the module with `E0277` (`H: Delims` is not satisfied), or with `E0220` for the
  short form `H::Open`. The same happened when the method's signature projected through such a
  parameter (`impl<A: HasOut>` with `-> <A as HasOut>::Out`). The local `__DecycleBody` trait
  repeated the impl's `where` clause, but not the bounds written on the parameters. Now it repeats
  them too. Writing the bound in the `where` clause was the workaround.
- **Structural: a type parameter may be `?Sized` inline.** For the same reason, `impl<H: ?Sized>`
  failed with `E0277` (the size of `H` cannot be known), while `where H: ?Sized` worked.

## [0.9.0] — 2026-12-05

This release breaks existing code (see **Changed** and **Removed**).

### Added

- **New module option `module = path`, the module's own absolute path**, as in
  `#[decycle::decycle(module = crate::m)] mod m { .. }`. In the items emitted as written, each bare
  or `self::` name of a type or trait declared in the module becomes `path::X` in type and bound
  positions. So a struct or enum of the module can be `#[announce]`d with bare fields (`Box<Term>`).
  Names in fn bodies, macro calls and nested modules, imported names, other paths, `Self` and names
  shadowed by a generic parameter are left alone. A type under an inactive `#[cfg]` counts as
  declared; one declared by a macro does not. The cycle is still read from the module as written,
  so `crate::m::Term` stays the opt-out.
  - The path starts with `crate`, `$crate` or `::` (with `extern crate self as ..`), has no
    generic arguments and ends in the module's name. Otherwise it is an error with a help line.
  - A path that is not this module's (`crate::m` for `crate::outer::m`) is an error at the
    `module` argument: ``cannot find type `__DecycleModule_..` in module `crate::m` ``.
  - The option is rejected on a trait. The programmatic forms are `ranked::process_module_at` and
    `structural::process_module_at`.

- **With `module = path`, the ranked engine reports an opt-out bound that closes a cycle.** This is
  a bound that names one of the module's structs, enums or unions by its path
  (`where crate::m::C: Loop`, or a `super::` path to it), directly or inside a wrapper the module
  implements. rustc used to report `E0275` on the engine's internals (`A: …::LoopRanked…`). Now the
  error is at the bound, and rustc adds no overflow errors of its own:

  ```text
  error: decycle: `crate::m::C` names `C` of this module by its path, so this bound is left as written, but `C`'s impl of `Loop` leads back to this impl (`A` → `C` → `A`): rustc cannot prove that cycle (E0275)
           = help: write `C` to make the bound part of the cycle decycle breaks
  ```

  decycle reports only overflows it is sure of: chains along bare bounds of the same trait, through
  the single, non-generic impls of the module's own types, with no attributes except lint levels
  and docs. Other cases are left to rustc as before. A chain with more bare bounds than
  `recurse_level` reaches the rank floor and compiles, so it is not reported (a call that reaches
  the floor then panics). The structural engine is unchanged.

- **Ranked engine: a `#[decycle]` trait can have another `#[decycle]` trait of the module as a
  supertrait** (`trait Eval: Base`). This used to be an error ("a #[decycle] trait cannot be a
  supertrait of another #[decycle] trait"). A subtrait impl can call the supertrait's methods on
  `Self` and on cycle members at any depth. The supertrait also pins `self.base()` in an `Eval`
  impl, as a `Self: Base` bound does; with neither, the call is `E0283` (see **Fixed**). Chains,
  several supertraits and generic impls work. A supertrait implemented outside the module for
  some type, or named by a path, stays the real trait: a subtrait impl can call its methods only
  by path (method syntax gives `E0283`/`E0275`). One case still panics past the floor: a generic
  supertrait method called on a type whose supertrait impl is generic over its cyclic parameter
  (`impl<T: Base> Base for Wrap<T>`). The structural engine is unchanged.

### Changed

- **Breaking: both engines read a cycle participant only by the name the module gives it, bare or
  `self::`.** This covers the trait of an impl, the trait and types of a bound, and the self type
  of an impl. Any other path (`crate::m::X`, `super::X`, `::krate::m::X`) is the opt-out: it names
  the item itself and is left as written. So a cycle through it fails to compile, not at run time,
  except a ranked chain longer than `recurse_level`. The error is `E0275`. With the ranked engine
  it can name internal `…Ranked` traits, or be an `E0277` when the module has several `#[decycle]`
  traits; `module = path` lets decycle report some of these first (see **Added**). Write the bare
  name to keep the item in the cycle.
  - **structural** used to match these paths by their last segment. Now
    `impl Loop for crate::other::B` beside a member `B`, or `impl Eval for <Q as P>::Out` beside a
    member `Out`, is no longer `E0119`, and `where crate::other::B<B>: Loop` is a wrapper around
    `B`, not `E0107`. A member inside an associated-type binding is now seen, and
    `<U as Tr>::Term` is no longer read as `Term`.
  - **ranked** used to take over `impl Eval for crate::m::Term` and then fail with an `E0275`
    wall. It also dropped `self::Term` from the cycle. Now `self::Term` names the member in both
    engines.
  - **Wrapped bounds, ranked:** a bound on a wrapper (`Vec<Box<Term>>: Loop`) still targets the
    bare members inside it. A member spelled by a path inside a wrapper (`(B, crate::m::C): Loop`)
    is neither an edge nor a bound, so a body that calls `C` gets `E0283`. If the module
    implements the wrapper, what its impl needs of the other parts becomes a premise (see
    **Fixed**).
- **The structural engine now always shares premises among the members of each cycle**, as the
  ranked engine does. Before, a member that reached a sibling whose impl alone needed `A: Clone`
  got `E0277`, unless a graph was supplied. Each impl in a cycle now gets the leaf premises of
  every impl its cyclic bounds reach, whatever the trait. Leaf premises are the `where`-predicates
  that are not cycle edges, inline parameter bounds and non-cyclic co-bounds. Generic parameters
  and `Self` are mapped through the bound: `impl<U> Size<U> for Term where U: Clone` gives
  `impl<T> Eval<T> for Expr where Term: Size<T>` the bound `T: Clone`. A bound on a wrapper
  around a member (`Tag<Term>: Size<T>`) reaches the member through the wrapper's impl. If the
  module implements the wrapper, only what that impl demands is followed:
  `impl<T, X> Size<T> for Tag<X>` passes on nothing, so callers of `Expr` need not meet `Term`'s
  premises. A wrapper whose impl is outside the module (`Box<Term>`) is taken to need every
  member inside it. A premise that cannot be written in the receiving impl is skipped silently:
  for example, one with a lifetime the bound does not fix, or `T::Out: Clone` where the bound maps
  `T` to anything but a type parameter of that impl (`Term: Size<Leaf>`; `Leaf::Out` would be
  `E0223`). If it was needed, you get the `E0277` you got before. Impls outside the cycle are left
  alone.
- **Breaking (ranked): a leading `::` on a one-segment trait path is the opt-out**, as it already
  was in the structural engine and for types. `impl ::Tr for X`, `where Y: ::Tr` and
  `<Y as ::Tr>::f` used to mean the module's `Tr`. Now they name `::Tr` itself, a crate in edition
  2018 and later, and rustc reports ``E0405: cannot find crate `Tr` in the list of imported
  crates``. Write `Tr` or `self::Tr`.
- **Breaking (structural): three forms are now rejected, with the ranked engine's errors.**
  - A glob `#[decycle] use path::*;` compiled and routed no trait. Now it is `glob is not supported
    in #[decycle] use`. Name the traits instead: `use path::{Tr, Other};`.
  - `#[decycle]` inside a nested module compiled, but was expanded on its own or as if outside the
    module. Now it is `#[decycle] is not supported in nested modules`. Move the module out.
  - `#[decycle]` on a trait alias failed as an unknown attribute. Now it is `#[decycle] is not
    supported on a trait alias`.
- **In a module with a cycle, the first faulty marker in source order is reported.** A marker with
  arguments (`#[decycle] takes no arguments on an item inside a #[decycle] module`) used to be
  reported first, ahead of earlier faulty items and of the value-generic growth error. The
  structural engine now reports the growth error first.
- **Structural engine: `Self` is found anywhere in a signature**, including array lengths and
  const arguments (`[u8; Self::N]`), associated-type bindings (`Fam<Assoc<Self> = u8>`), attributes
  of fn pointer parameters, and `impl Trait` and `dyn` types. A parameter or return type that
  mentions `Self` only there is now cast to the terminator's type. Some such signatures used to
  fail on generated code (`E0271`, `E0562`). They are now rejected up front with the engine's own
  errors: a method-level bound mentioning `Self` there, an argument-position `impl Trait` with
  `Self` in a generic argument (`Option<impl Fn(&Self)>`), and a `dyn` parameter type or qualified
  projection that mentions `Self` only in an expression. With a `#[decycle] use`d trait, naming the
  concrete self type there (`Box<dyn Iterator<Item = A>>`) is rejected like `&A`. A wrapped bound
  whose container names an impl parameter there no longer gets a forwarding assertion that names
  the parameter out of scope.

### Removed

- **Breaking: the obligation-graph API is removed**, with no deprecation period:
  `ranked::process_module_with_graph`, `ranked::finalize::finalize_with_graph` (and its
  `emit_contracts` form), `structural::process_module_with_graph`, the `decycle::analysis` module
  (`analyze_module`, `analyze_items`, `cyclic_subgraph`, `with_nodes`, `EdgeKind`) and the
  `decycle::safegraph` re-export. The engines now read the cycle from the module's spelling only,
  and share leaf premises themselves (see **Changed**). The plain entry points stay, behind the
  `api` feature: `process_module` and `process_module_at` of both engines, and
  `ranked::finalize::finalize` with its `AlsoRank` hook.

  **Migrating a macro that generates impls for an engine:** bring in each routed trait with
  `#[decycle] use path::to::Trait;` and call the plain `process_module`. Then:
  - name the routed trait bare in every impl header (`impl<S, A> Parse<A> for Expr<S>`);
  - name it bare in a where-bound only when the bounded type names a type the module declares,
    generated helper types included (`Vec<Box<Stmt<S>>>: Parse<A>`);
  - name it by full path in every other bound (`crate::lexer::Integer: ::syan::Parse<A>`), so the
    bound is a premise, not an edge.

### Fixed

- **Ranked engine: an item marked twice (`#[decycle] #[decycle] trait Tr`) is now marked once**, as
  in the structural engine. A macro that marks the items it emits can produce this. The second
  marker used to stay on the item and fail: as an unknown attribute (``cannot find attribute
  `decycle` in this scope``) on a trait, or with "place it inside module annotated with
  #[decycle]" on a `use`. Arguments on the second marker now give the same error as on the first.
- **A cycle that alternates between traits now shares its premises, in both engines**
  (`Expr: Eval` needs `Term: Size`, which needs `Expr: Eval`). Premises used to be shared only
  among impls of one trait. With `structural` this was `E0277` (``the trait bound `T: Clone` is
  not satisfied``). With the ranked engine, a recursion past the floor panicked ("re-entry fn not
  registered before the floor was reached"). This lifts the documented heterogeneous side-bound
  limitation. The ranked engine still leaves out some premises, and such a side bound still panics
  past the floor: one that names `Self`, or whose bound has a non-`'static` lifetime, a `for<..>`
  binder, a const parameter, a projection like `T::Out`, `Fn(..)` sugar or an associated-item
  constraint. A premise on a parameter with inline bounds joins them, so
  `clippy::multiple_bound_locations` stays quiet.
- **Ranked engine: a call whose rank nothing pins is now a compile error (`E0283`), not a run-time
  panic.** Examples: `self.base()` in an impl of another trait with no `Self: Base`, or
  `(B, Foreign).step(n)` through `impl<X: Loop, Y: Loop> Loop for (X, Y)` when `Foreign`'s impl is
  outside the module. The floor was the only impl left, so it was picked and the call panicked
  ("re-entry fn not registered", or "cycle limit reached" with `support_infinite_cycle = false`).
  Each floor now has a decoy twin, so every trait solver reports the call as ambiguous. A pinned
  rank is unaffected. Stable's solver already rejected `self.base()`, but nightly's new solver
  (rust-lang/rust#160619) did not, so such a call that used to run may now fail on nightly. The
  pair call compiled on every solver, so it may now fail on stable too; it ran only if the call was
  never reached at the floor. Pin `self.base()` with a bound (`Self: Base`) or a call by path
  (`crate::m::Base::base(self)`). See the README for the pair.
- **Ranked engine: a call through a wrapper whose parts are partly outside the cycle now works.**
  Example: `impl Loop for A where (B, crate::other::Leaf): Loop`, with
  `impl<X: Loop, Y: Loop> Loop for (X, Y)` in the module and `Leaf: Loop` outside it. The call
  `(B, crate::other::Leaf).step(n)` panicked in 0.8.1 ("re-entry fn not registered"), and the
  decoy twin above made it `E0283`. Now it runs: the engine keeps the wrapper as an edge, and
  each type outside the cycle that the chain reaches gets a
  ranked impl that forwards to the original trait. A cycle through a participating container
  (`Wrap<Stmt>: Tr` with `impl<T: Tr> Tr for Wrap<T>`) also no longer overflows. Where a
  forwarding impl could overlap another ranked impl, the call stays `E0283`. This is the case for
  a part named by a `use .. as` rename, a type alias, a relative path or a path to a member; a
  part the module spells two ways with the same last segment; and a part an impl of the module may
  implement (`::std::vec::Vec<u8>` beside `impl<T: Loop> Loop for Vec<T>`; write `Vec<u8>`). A type
  alias declared outside the module is not seen: if it and another path name one type, both get a
  forwarding impl, and the build fails with `E0119`. A wrapper whose impl is outside the module is
  still reached by path only.
- **Ranked engine: a doc comment or string that names a wrapper's parameter no longer blocks the
  call through the wrapper.** A wrapper whose associated item uses a parameter
  (`type Out = X::Out;`) is not planned through, so a call through it is `E0283`. Text such as
  `/// The pair of an X and a Y` used to count as a use. Now only identifiers count, also inside
  macros.
- **The ranked engine's expansion is now deterministic.** In a module with several `#[decycle]`
  traits, the generated items came out in a different order on each compilation, and so did the
  error an up-front check reported first. The items now follow the traits' declaration order.
- **The value-generic growth check no longer rejects an impl for a qualified-self type**
  (`impl Eval for <Q as P>::Out`) whose last segment is a member's name. As in the ranked engine,
  such a type is not a cycle member, so the module now compiles with that engine. The structural
  engine still reads the type as the member, so there the impl now fails with `E0119`
  (conflicting implementations) instead of the growth error.
- **Ranked engine: an error on a `Self` copied from a signature now points at your `Self`.** It
  used to point at `#[decycle]`, and rustc suggested `&#[decycle]` (for example, an impl for `str`
  taking `other: Self`). Now it merges with the same error on your impl.
- **Ranked engine: no run-time panic ("re-entry fn not registered") when a member of a cycle of
  several impls has a premise on the original trait**, such as `crate::other::Stmt: Tr`, and the
  recursion passes the floor. The walk behind the re-entry registrations followed such a bound
  as an edge of the cycle, found no impl to descend into and gave up, and the premise was not
  shared with the member's siblings. It is now a premise like any other, and it is shared, also
  when that type has the name of a member (`crate::other::Stmt` beside a member `Stmt`).
- **Structural engine: a body now sees another member's associated types.** The engine keeps a
  bare cyclic bound (`Stmt<S>: Tr<A>`) as a where-clause on the impl that runs the body, to pin its
  generics. That where-clause hid `Stmt`'s impl, so `<Stmt<S> as Tr<A>>::Error` was opaque in the
  body, and a body that needed it to be `Stmt`'s own error failed to compile (`E0277` on `?`, or
  `E0308`). The kept bound now states the associated types of the member's impl
  (`Stmt<S>: Tr<A, Error = X>`), as you would write by hand. This is done only when exactly one
  impl of the module matches the bound and the type names neither `Self` nor a cycle member. A
  generic or `#[cfg]`-gated associated type, or one the bound already binds, is left as written.
  The ranked engine is unchanged: there, a body sees the type only when it calls by the trait's
  path (`<Stmt<S> as crate::Tr<A>>::run`). Adding the binding to its bounds would make a call whose
  rank is inferred overflow (`E0275`).

## [0.8.1] — 2026-11-30

### Fixed

- A trait that `decycle::check` rejects is still announced. The check reports with `abort!`, which
  made the call that answers announce's attribute query output only the error, so the trait and its
  trampoline were never emitted and a `#[decycle] use` of the trait had nothing to expand (it
  reported nothing, or an unresolved import, depending on rustc). The check now sets the forwarded
  query as the dummy of the expansion, so that the use reports its own error next to the check's.

## [0.8.0] — 2026-11-30

### Changed

- **Breaking: announce 0.3.** `decycle`, `decycle-macro`, `decycle-impl`, the re-export
  `decycle::announce` and the dev-dependency `announce-std` take 0.3.0. Every call of the trampoline
  chain now starts with `@announce_format "2"`, which a trampoline made by announce 0.2 does not read:
  a trait announced by announce 0.2 (or by decycle 0.7, which re-exports it) cannot be `#[decycle]
  use`d by this version, and the crate that defines it has to move to announce 0.3 too. A
  `macro_rules!` callback that parses what the trampolines call matches
  `(@announce_format "2" [$($list:tt)*] ..)`.
- The option of `#[announce]` that names the announce crate is `announce = path` (it was `crate =
  path`; announce 0.3 still reads `crate = ..`, as `announce = ..`, but reports an error). So
  `#[decycle]` on a trait outside a module expands to `#[announce(announce = ::decycle::announce,
  allow_std_prelude = true)]`, or `announce = PATH::announce` with `decycle = PATH`, and the hint of
  the removed `mock` option names `announce = ..`.
- `decycle::check` runs once, while `#[announce]` expands, on the trait as written there: a `#[cfg]`
  inside the trait is not evaluated yet and the attribute macros below `#[announce]` have not run. It
  cannot be called by hand any more.
- `#[decycle] use` accepts a trait announced with a `repeater = ..`. The carried trait is
  `Entry::item_resolved`: its relative types are written through the repeater, so they name the
  trait's own types and not the items of the same name in the module, and the errors that the
  announcement carries (a relative trait path, for example) are reported at the `use`. The MSRV stays
  1.71 (announce 0.3 needs 1.57).

## [0.7.0] — 2026-10-18

### Changed

- **Breaking: announce 0.2.** `decycle`, `decycle-macro`, `decycle-impl` and the re-export
  `decycle::announce` take announce (and `announce-std`) 0.2.0. Every call of the trampoline chain now
  starts with `@announce_format "1"`, which a trampoline made by announce 0.1 does not read: a trait
  announced by announce 0.1 (or by decycle 0.6, which re-exports it) cannot be `#[decycle] use`d by
  this version and fails with announce's "invalid trampoline input"; the crate that defines it has to
  move to announce 0.2 too. `FinalizeArgs` accepts the prefix (`ContList::invoke` writes it), and a
  `macro_rules!` callback that parses what the trampolines call has to accept it:
  `(@announce_format "1" [$($list:tt)*] ..)`.
- Several announcements of one trait make one trampoline in announce 0.2, so `#[decycle]` on a trait,
  which expands to `#[announce]`, combines with an `#[announce(..)]` written beside it
  (`decycle::check`), in either order, where announce 0.1 made a second trampoline (E0252). The
  expansions of `#[decycle] mod` are unchanged. The MSRV stays 1.71 (announce 0.2 needs 1.57).

## [0.6.0] — 2026-10-15

### Changed

- **Breaking: `#[decycle]` on a trait outside a `#[decycle] mod` now just announces it.** It
  expands to [`#[announce]`](https://docs.rs/announce) (re-exported as `decycle::announce`):
  `#[decycle::announce::announce(crate = ::decycle::announce, allow_std_prelude = true)]`, or
  `crate = PATH::announce` with `decycle = PATH`. Write `#[announce]` directly for its options
  (`mock`, checks). The trait is carried by announce's own trampoline, as written, and
  brought into a module with `#[decycle] use` as before; the module-side machinery is unchanged. The
  other options of the old form are errors:

  | was | now |
  | --- | --- |
  | `#[decycle]` | `#[decycle]` (expands to `#[announce(crate = ::decycle::announce, allow_std_prelude = true)]`) |
  | `alter_macro_name = N` | none: `#[decycle] use` the trait by its own name |
  | `decycle = path` | unchanged: the trait is announced with `crate = path::announce` |
  | `marker = path` | none: write the trait's paths absolutely (`crate::..`, `::krate::..`) |
  
  Writing `alter_macro_name`, `marker` or `mock` is an error that names its replacement, and so is a
  module option (`structural`, `recurse_level`, `support_infinite_cycle`) on a trait.
- **`type-leak` is no longer a dependency** of `decycle`, `decycle-macro` or `decycle-impl` (it
  remains in the graph only as a dependency of `announce`). The relative-type interning it did for
  `#[decycle] trait` (`marker`, `allowed_paths`, the hidden `Repeater` trait) is gone with that form:
  `#[announce]` checks at the definition that every path in the trait resolves in other crates, and
  reports a relative one (`Local`, `super::X`, `std::vec::Vec<u8>`) as an error naming it. A trait
  that used `marker` to carry a relative type spells it absolutely now (`crate::Local`); bare std
  prelude names (`Clone`, `Vec<u8>`, `Option<T>`) stay accepted by `#[decycle]` (it passes
  `allow_std_prelude = true`), but a plain `#[announce]` needs that option. announce's own
  `repeater` option is not supported by `#[decycle] use`. `allowed_paths` is no longer recognized
  at all (an unknown option).
- Removed from the public surface: `decycle::type_leak`, `decycle_impl::type_leak`,
  `decycle_impl::process_trait` (nothing remains for it to do) and the hidden
  `decycle::Repeater`.
- **New default feature `announce`.** It gates the `decycle::announce` re-export; everything else
  (`#[decycle] mod`, `#[decycle] use`, `decycle::check`) needs no feature. It is taken from announce
  0.1.1 without that crate's `proc-macro-api` feature (`proc-macro2`/`syn`, `announce::helper`), so it
  does build for a core-only target: a `#![no_std]` crate with
  `decycle = { default-features = false, features = ["announce"] }` can announce a trait
  (`#[announce]`, `decycle::check`) and use `#[decycle]` (CI builds such a consumer for
  `x86_64-unknown-none`). `api` is what stays off for `no_std`, as before.
- The trampoline's wire format changed: `FinalizeArgs` now parses an announce input
  `[list] ENTRY* REST`, and its `ToTokens` writes `[list] REST`; `FinalizeArgs::cont_list` and
  `FinalizeArgs::rest_tokens` are new. A trait defined with decycle 0.5 is not announced and cannot
  be `#[decycle] use`d from 0.6. An announced trait depends on announce 0.1 and not on decycle at all,
  so the crate that defines it does not have to run the same decycle version as the one that uses it.
- **`decycle-impl` uses `safegraph` 0.3** (was 0.2), the version `type-leak` 0.8 uses through
  announce, so one copy of safegraph builds instead of two. `decycle::safegraph` (the re-export) and
  the `VecGraph` that `analysis::analyze_module` returns follow: in 0.3 a scope hands out
  `NodeIxRef`/`EdgeIxRef` handles (`ctx.node_indices()`, `ctx.edge_indices()`), turned into the
  copyable `NodeIx`/`EdgeIx` with `.to_ix()`, and `ctx.endpoints(e)` is an iterator rather than an
  array.
- **A stand-in named differently from the trait it stands in for has to be renamed**
  (`mock = path` with a name of its own: `#[decycle] use stand::Sz as Size;`). A stand-in is not the
  trait, so left unrenamed the impls would not be matched to it and the module would fail with an
  unrelated `E0275`; the ranked engine reports an error that names the `as` to write. (The structural
  engine reads no trait through a `#[decycle] use`, so it cannot tell, and still fails with the
  `E0275`.) The alias is the name the impls spell, so a stand-in `use`d `as` a third name
  (`use real::Size as Cnt; #[decycle] use stand::Sz as Cnt;`) works too. Under
  `#[decycle(structural)]`, which reads no trait through a `#[decycle] use`, the `use` is exempt from
  `unused_imports`, so such a renamed stand-in does not fail `#![deny(warnings)]`.

### Added

- `decycle::announce`, the re-export of the announce crate (feature `announce`), and
  `decycle::check`: list it among the options of `#[announce]` to validate a trait at its
  definition. It rejects a default on a generic parameter, a return-position `impl Trait` in a
  method and an `async fn` in a method, the rules that depend on the trait alone, with the error a
  `#[decycle]` module would give when it receives the trait. The default-parameter rule belongs to
  the ranked engine only, and `decycle::check` enforces the ranked engine's rules;
  `decycle::check(structural)` skips it for a trait meant for `#[decycle(structural)]`, which accepts
  a default. (The functions behind them in `decycle-impl` are internal, `#[doc(hidden)]`, and not an
  API.)
- A plain `#[announce]` trait can be brought in with `#[decycle] use`, including an
  `#[announce(mock = ..)]` copy such as `announce_std::fmt::Display` (treated as the real trait).
  `#[announce(mock = path)]` declares a stand-in for the real trait at `path`: only its trampoline
  `Stand!` is emitted, at the item's path and visibility, and `#[decycle] use` sites treat the entry
  as the real trait (its ident becomes `path`'s last segment, so `impl RealTrait for X` is matched).
- `#[decycle] use` of an announced item that is not a trait is a clear error at the `use`
  (`` #[decycle] use: `X!` is not a trait ``), not at the definition, which may be in another crate.

### Fixed

- Nested `#[cfg]`s in a foreign announced trait are evaluated in the defining crate, so a
  cfg'd-out method no longer reaches the `#[decycle] use` site. In 0.5.3 the consuming crate
  evaluated them, and a method gated with `#[cfg(any())]` failed with `E0576` (cannot find method
  `gone` in trait `Gen`).
- `$crate` and `$(..)*` macros in default method bodies of a foreign announced trait work.

## [0.5.3] — 2026-09-27

### Changed

- **A `macro_rules!` definition inside a ranked `#[decycle]` module is now accepted** and re-emitted
  in place, instead of being rejected with "macro is not supported in #[decycle] module". It is
  emitted ahead of the helper modules that carry the rewritten impls, so the macro remains usable
  inside cyclic impl bodies. (The structural engine already passed it through.) An item-position
  macro *call* is still rejected, since it may expand to impls decycle cannot see.

## [0.5.2] — 2026-08-16

> **Release status.** This section spans several releases, because the workspace version is
> bumped when a release is cut rather than per change. 0.5.0 and 0.5.1 were published from it
> (0.5.1 on 2026-08-08, from commit `a085766`); no release has been yanked, and there is no 0.4.x.
>
> **New in 0.5.2:** the *Fixed — correctness (2026-08-15 audit)* entries below, plus three changes
> that were committed after the 0.5.1 publish and so never shipped — the doubled `?Sized`
> relaxation fix, the `__DecycleBody` where-predicate restatement, and the value-level
> instantiation-growth rejection.
>
> **This is a patch-numbered release that contains behavior breaks.** Under Cargo's rules a
> `0.5.1 → 0.5.2` bump is treated as compatible, so `cargo update` will pull it into existing
> builds; several inputs that previously compiled are now rejected. They are listed under
> *Breaking in 0.5.2* below.

### Breaking in 0.5.2

Each of these previously compiled and now does not. All are narrow, and each error names the fix.

- **A `#[decycle]` trait may no longer declare a defaulted generic parameter** (`trait Ca<T = u8>`).
  Only the *omitted-argument* spelling was actually broken; declaring a default and writing the
  argument at every use site worked. The rejection is therefore broader than the defect, and was
  chosen because the marker and fn-pointer alias place trait generics and method generics in one
  parameter list, where a carried-through default is not expressible (`generic parameters with a
  default must be trailing`). Spell the parameter at every use site instead.
- **`marker` is now genuinely required** on a standalone `#[decycle]` trait naming a relative type
  path, as the documentation always claimed. It was previously accepted and silently ignored,
  because the interning pass never ran.
- **Arguments on a `#[decycle(...)]` attached to an item *inside* a `#[decycle]` module are now
  rejected** rather than discarded. Engine options belong on the enclosing `mod`; writing
  `#[decycle(structural)]` on an inner trait previously selected the ranked engine in silence.
- **Structural: a method generic whose bound mentions `Self`** (`F: Fn(&Self)`) is rejected. It
  could never compile; use `fn(&Self)`, `&dyn Fn(&Self)`, or the ranked engine.

### Fixed — correctness (2026-08-15 audit)

Three of these were **silent** rather than an error, which is the class this section is most
concerned with: `super::` resolving to the wrong item, the obligation-graph API reporting no
cycle for a cyclic module, and `#[decycle(structural)]` on an inner item selecting the ranked
engine. The rest are valid programs that failed to compile, or diagnostics that misdirected.

- **`super::` in expression position resolved to the wrong item (ranked).** `LiftRelative`
  lifted `super::` paths in type, trait-bound and qself position but left plain value paths
  "to resolve normally" — except adopted impls are re-emitted one or two modules deeper, so
  `super::` then named the shadowing module instead of the intended parent. The path still
  resolved, to a *different* item: a body calling `super::helper()` silently got the module's
  own `helper` (1) instead of the crate root's (100), with no error or warning. Value paths
  are now lifted through the same `__DecycleRelMod_*` alias (struct literals and patterns
  included); the two shapes that cannot be lifted — a relative path inside a macro invocation,
  and a `use super::…;` in a method body — are rejected rather than left wrong.
- **The growth check rejected valid programs.** Call sites were matched on method *name*
  alone, with arguments mapped by position in the caller's own signature, so a same-named
  method on an unrelated trait taking its parameter by reference was reported as "reborrows
  its own by-value generic parameter". The code compiled and ran fine without `#[decycle]`,
  and there was no escape hatch short of renaming the other trait's method. A flagged call
  must now resolve to the cycle's own trait method. Fixing the argument offset also exposed a
  true positive the old mapping had been hiding (UFCS calls were off by one).
- **A foreign type sharing a cycle head's last path segment injected a sibling's premises.**
  `crate::other::B: Tr` was read as the local member `B`, so an unrelated impl's `where`
  bounds were unioned into the cycle's impl — renaming the foreign type made the identical
  program compile. Bound targets are now matched with the bare-or-`self::` rule the peel and
  contract passes already used. The same root cause turned one intended abort into a
  138-line `TrRanked` wall.
- **The obligation-graph API dropped nested participants** when a bound's head was itself a
  participant, so `cyclic_subgraph` returned an *empty* cycle set for a fully cyclic module and
  the documented analyze → subgraph → process workflow silently emitted no terminators.
- **A cross edge to a generic cyclic method is now registered** instead of always failing
  closed at the floor. A generic method reached from a non-generic caller — where nothing in
  scope can name the type argument — still fails closed, as documented.
- **`where Self: OtherTrait` lost its cross-edge registration**, because the target stayed a
  literal `Self` and never unified. It is now resolved to the impl's own self type, which also
  removes a latent `E0411` in the generated register-once fn.
- **`size_of::<Self>()` was folded into the re-entry key unconditionally**, so an
  `impl<T: ?Sized>` failed with an `E0277` spanned at the attribute, citing a std internal and
  advising the user to remove `?Sized` from their own API. The fold is now gated on a real
  sizedness check.
- **Raw identifiers panicked the macro.** `struct r#loop` or `mod r#match` produced
  `"__DecycleNat_r#loop_m" is not a valid identifier`.
- **The `marker` / type-interning path for a standalone `#[decycle]` trait was dead.**
  `reduce_roots()` was never called, so nothing was ever interned, `marker` was accepted and
  ignored, and its own "specify `marker`" abort was unreachable; the emitted trait was also
  snapshotted before the interning rewrite. A trait naming a crate-local type now works.
  Consequently `marker` is now genuinely *required* where the docs already said it was.
- **Prelude trait bounds were rejected on a standalone `#[decycle]` trait** with a bare
  "use absolute path": the leaker config never allowed the std prelude. `T: Clone` works now.
  (Bounds with arguments, e.g. `Into<usize>`, must still be spelled absolutely — that
  comparison lives in `type-leak`.)

Structural engine:

- **Associated consts were ambiguous inside a cyclic body** (`E0034`), despite being listed as
  supported: `__DecycleBody` declared them alongside the real trait. Only associated *types*
  are declared there now — and those turn out to be load-bearing, not merely harmless.
- **An impl spelling the concrete self type where the trait says `Self`** — legal Rust — failed
  with `E0053` whose "help" told the user to write `__ATerm_<nonce>`. Such signatures are now
  canonicalised against the trait declaration, and where the declaration is not available
  (a `use`-imported trait) the error names the actual fix.
- **A method generic whose bound mentions `Self`** (`F: Fn(&Self)`) could never compile, and
  two of the engine's own diagnostics recommended it. It is rejected with a clear message and
  those diagnostics now point at `fn(&Self)` / `&dyn Fn(&Self)`.
- **Method attribute macros expanded twice**, contradicting the documented contract:
  `#[tracing::instrument]`-style attributes produced two nested spans per call, and an
  attribute emitting a named item failed outright with `E0407`.
- **`#[decycle(...)]` arguments on an item *inside* a `#[decycle]` module were silently
  discarded** — including `structural`, so a user who annotated the inner trait instead of the
  module silently got the ranked engine. They are now rejected.

### Fixed — soundness (2026-08-04 audit)

Three memory-unsafety classes, each pinned by `tests/ub_regressions.rs` and now
exercised by a miri CI job. These fixes close the specific classes the audit found;
they are not a claim that the engine as a whole is proven sound.

- **Ranked re-entry registry could call the wrong function (critical).** Registration was
  last-writer-wins, so a nested descent started from the middle of a method body (e.g. a
  visitor hook) overwrote the registry slot the enclosing frame would read at its floor;
  the floor then transmuted and called the *other* instantiation's fn — observably wrong
  results, and an observed SIGSEGV when the colliding closures' captures differed in kind —
  from entirely safe code at the default `recurse_level`. Registrations are now scoped: a
  per-frame guard rolls back what its frame's registrations *displaced* when the frame
  exits, including on unwind. A registration that created its slot deliberately persists —
  the documented "unbounded once primed" bare-param behavior and post-panic healing depend
  on that.
- **Fn-pointer provenance UB (ranked, every floor crossing).** The re-entry fn pointer was
  laundered through a `usize` (registered `as usize`, stored as `usize`, transmuted back
  and called), which strips provenance — UB on every unbounded floor crossing (miri:
  "it has no provenance"). The registry now stores `*const ()` end to end.
- **`&dyn Fn(&Self)` wrong-vtable UB (structural).** Forwarding a `&dyn Fn(&Self)`
  argument into terminator space transmuted the trait object, but `dyn Fn(&A)` and
  `dyn Fn(&__ATerm)` are *different traits*, so the wide pointer kept a vtable naming the
  wrong one (miri: "wrong trait in wide pointer vtable"); the size guard structurally
  cannot catch it. The argument is now re-wrapped in a stack adapter closure so the new
  trait object is built by ordinary compiler coercion. Other `Self`-mentioning
  higher-order shapes that cannot be rebuilt this way (`FnMut`/`FnOnce`, `&mut dyn ..`,
  by-value/boxed objects, extra bounds like `+ Send`, user traits) are now rejected with a
  compile error instead of being silently punned; the plain `fn(&Self)` pointer cast is
  ABI-compatible and unchanged.
- A decycled call running from a thread-local destructor now hits the ordinary fail-closed
  panic instead of aborting the process inside `std` with an `AccessError`.

### Changed — closures can no longer instantiate a cyclic method in unbounded mode (**breaking**)

- The re-entry registry keys on `type_name`, and rustc renders every closure and `async`
  block in a function as `{{closure}}`, with no disambiguator — two of them in one
  function produce the *same* key, and the layout fingerprint only separates closures
  whose captures differ in size/align (a property of the captures, not the code). A cyclic
  method instantiated with such an **anonymous type** is now rejected at runtime,
  deterministically on its first call — a panic whose message contains "anonymous type" —
  rather than depending on whether a collision actually occurs. Workarounds: pass a named
  function, coerce a non-capturing closure to a function pointer (`f as fn(_) -> _`), or
  set `support_infinite_cycle = false` (bounded mode emits no registry and accepts
  closures unchanged). The structural engine is unaffected.

### Changed — deep unbounded recursion uses ~12% more stack per frame

- The registration-scope guard must live across each frame's recursive call, so a deep
  unbounded descent costs more stack: 20,000 frames needed ~2.0 MiB before, ~2.25 MiB
  now — which straddles the 2 MiB default of a Rust test thread. Size the thread
  explicitly for very deep recursion.

### Added — public obligation-graph API: `decycle::analysis` (**breaking** re-export changes)

- New engine-independent `decycle::analysis` module — code-free inspection of a module's
  obligation graph over type idents, each edge labelled `Direct` or `Peeled`:
  `analyze_module` reads a module's classification back out, `cyclic_subgraph` restricts a
  graph to the nodes on a cycle, `with_nodes` adds participants discovered later. The
  result feeds `ranked::process_module_with_graph` / `structural::process_module_with_graph`.
  `decycle::safegraph` is re-exported so callers can name the returned `VecGraph` without
  depending on `safegraph` themselves.
- **Breaking:** the 0.3.0-era flat re-exports `decycle::process_module`,
  `decycle::process_trait`, and `decycle::finalize` are removed. The programmatic API now
  lives under the per-engine modules: `decycle::ranked` (`process_module`,
  `process_module_with_graph`, `process_trait`, `finalize::finalize`) and
  `decycle::structural` (`process_module`, `process_module_with_graph`).

### Added — reject value-level instantiation growth

A cyclic trait method that takes a generic parameter **by value** and **reborrows it** at the recursive
call now gets a clean, actionable error instead of a diagnostic naming generated internals:

```rust
#[decycle] pub trait Eval { fn eval<S: Src>(src: S, depth: u32) -> u32; }
impl Eval for A where B: Eval {
    fn eval<S: Src>(mut src: S, depth: u32) -> u32 {
        <B as Eval>::eval(&mut src, depth - 1)   // ← eval::<S> → eval::<&mut S> → …
    }
}
```

The *obligation* cycle is breakable and both engines break it; the **instantiation** cycle is not — the
growth is in the monomorphisation, one `&mut` layer per level. This is the value-level twin of the
non-regular where-bound already rejected in `ranked::finalize`, and like that one it cannot reject a
working program: rustc itself reports the class as `reached the recursion limit while instantiating`
(no error code, span only on the call), as an `E0275` against whatever blanket impl `&mut _` happens to
need — pointing at that innocent blanket — or, when only some call sites reborrow, as an ICE
(`failed to resolve instance for …`). None of the three names decycle, the growing parameter, or the
fix.

The check is engine-independent (both entry points run it), syntactic, and deliberately narrow, since a
false positive would reject a working program. It fires only when the impl's self type is a cycle
member, the method has a by-value method-level generic (including argument-position `impl Trait`), the
body calls a method of the *same name*, and the argument at that position is `&`/`&mut` rooted at a
binding derived from that parameter. So `eval(src, ..)` (moved on unchanged), `eval(&mut local_buf, ..)`
(a fixed type) and `eval_by_ref(&mut src, ..)` (callee takes `&mut S`) all still compile.

Taint follows `let` chains through method calls, because `let s = src.into_src();` is the real-world
spelling. A local with an **explicit type annotation naming no method generic** is treated as fixed, so
the one false positive the heuristic can produce is fixable in one line — and the diagnostic says so.

Pinned by `tests/ui/value_generic_growth_{ranked,structural,apit}.rs` and
`tests/ui/pass/value_generic_no_growth.rs`.

### Fixed — correctness and diagnostics

- **Structural: a method signature may project through a param bound.** The local
  `__DecycleBody` trait's declaration renders its generic params with every bound stripped
  (a bound may itself be the cyclic one, and re-stating it would put the cycle back). But
  `__run`'s signature is copied verbatim from the user's method, so a return or argument
  type of the form `<A as HasOut>::Out` made the declaration ill-formed on its own —
  `E0277: the trait bound A: HasOut is not satisfied` — even though every generated impl and
  the single call site could prove it. The declaration now re-states the **reduced** impl's
  where-predicates: cycle-free by construction, and provable at the call site, which sits
  inside the terminator impl carrying exactly them. Predicates whose *bounds* mention `Self`
  are skipped, since `Self` denotes the terminator there but the natural type at the
  declaration. Pinned by `tests/structural_body_trait_where.rs`.
- Premise sharing is scoped to the impls a rank chain can actually reach: an acyclic impl
  of a cycle's trait no longer silently inherits the cycle's side-bounds, and a predicate
  naming a sibling impl's lifetime is no longer injected into an impl without that
  lifetime (was E0261 on code that compiles without the macro).
- Cycle-head aliasing is scope-aware: an impl/method generic parameter that shadows a
  cycle-head name is no longer rewritten into the struct (was E0207 plus phantom bounds);
  cycle-head names inside an allowlist of std macros (`matches!`, `assert_eq!`, …) are now
  rewritten, so they no longer hit E0659 where a plain `match` compiled.
- A foreign type sharing only its last path segment with a cycle head is no longer
  misread as a cycle member (was a 14-error rank-lowering cascade against the foreign
  type; now a single error on the offending bound line).
- Ranked cross-edge calls on traits with lifetime parameters: the rank argument is now
  placed after the lifetime arguments actually *written* (elided lifetimes used to cause a
  bare proc-macro panic, and a partially-written argument list could put a user type in
  the rank slot).
- Structural: parameters/returns typed through a `Self` projection (`Self::Out`) are
  resolved against the impl's own associated types before casting (was E0308); `mut self`
  receivers now compile — and mutate.
- Two token-identical `#[decycle]` traits in one crate no longer collide (was E0428): the
  carrier-macro discriminant is now fresh per invocation instead of a hash of the trait's
  tokens.
- `decycle::analysis` no longer fabricates a graph edge from a bound targeting one of the
  impl's own generic parameters, and no longer panics on raw identifiers (`r#loop`).
- Front-door errors: `structural` on a *trait* item, a duplicated attribute argument
  (`recurse_level = 5, recurse_level = 2`), and a doubly-applied `#[decycle]` are now
  single clear errors instead of silent misbehavior or a diagnostic cascade.

### Added — structural unroll mode (`#[decycle(structural)]`)

- A second, self-contained algorithm for breaking method-recursion cycles, selected with the new
  `structural` flag: `#[decycle(structural)] mod … { … }`. It has **no runtime** (no registry, no
  re-entry fn pointers, no `type_name` keys) and its **generated code uses no `type-leak`** —
  everything is resolved at compile time. (The proc-macro crate always links `type-leak` — a
  non-optional dependency backing the trait-level `#[decycle]` attribute — so it is a build
  dependency regardless of which engine you use.)
- Mechanism: per cycle-member type it emits a `#[repr(transparent)]` terminator `__XxxTerm(pub Xxx)`
  (matching `Xxx`'s visibility) and puts each trait impl on the terminator via a *trait-def-inside-body*
  pattern (a private local trait whose method holds the original body verbatim, implemented for the
  natural type so `self`/`Self`/constructors resolve unchanged); the natural type's impl delegates to
  the terminator by a same-layout `transmute_copy`. The obligation cycle is broken by stripping the
  cyclic `where`-bounds; a bare cyclic bound is kept on the local body impl so it still pins otherwise-
  uninferable generics (`B: Frob<N>` for `B.frob(n)`), while resolving on sight through the natural impl.
- Scope: like the ranked engine it only unrolls impls of traits annotated `#[decycle]` in the module.
  Supports self-cycles, multi-type and multiroot cycles, **cross-trait** cycles (`Expr: Eval → Expr:
  Size → Expr: Eval`, keyed on a `(type, trait)`-pair obligation graph), all receiver shapes
  (`&self`/`&mut self`/owned/`self: Box<Self>`), method generics, argument-position `impl Trait`,
  associated types/consts, and multiple `#[decycle]` traits per type. When a *wrapped* cyclic bound is
  stripped (`Box<Stmt>: Tr`) it emits a compile-time forwarding assertion `for<T: Tr> Box<T>: Tr`.
- Not supported (use the default ranked engine): **growing-type-argument** recursion — a return-position
  `impl Trait` or a backtracking `Dup<…>`-style stream whose type grows one wrapper per descent level.
  `recurse_level` / `support_infinite_cycle` are rejected with `structural` (there is no rank floor —
  depth is bounded only by the OS call stack). Unbounded by construction.

### Added — `impl Trait` arguments bounded by a cyclic trait

- Input-position `impl Trait` in `#[decycle]` trait methods now works when the bound names
  a *cyclic* `#[decycle]` trait defined in the same module (`fn sink(&self, other: impl Feed, ..)`
  with `Feed` decycled). Previously this failed to compile (E0276 + E0277): the desugared
  method-generic bound was rank-lowered to `FeedRanked<Rank>` in the inductive impls but kept
  public on the ranked trait definition, and neither spelling is satisfiable for an argument
  that is a value from outside the cycle (threaded through every rank, and only ever `T: Feed`
  at the public boundary). The bound is now kept on the **public** trait consistently across the
  ranked trait definition, the inductive impls, the leaf impls, and the re-entry fn — the
  inductive impls qualify it with `super::` to escape the `shadowing_module` dummy that rebinds
  the bare trait name. Works in both modes and past the floor; the cyclic trait may be generic
  (`impl Feed<u8>`). Non-cyclic APIT bounds (`impl Fn(..)`, HRTB, multiple params) are unchanged
  at compile time — but note the separate Unreleased change above: instantiating a cyclic method
  with a *closure* (as opposed to a named type or fn pointer) is now rejected at runtime in
  unbounded mode. Return-position `impl Trait` remains a clean compile error in unbounded mode.

### Changed — return-position `impl Trait` (RPITIT) rejected earlier and more clearly

- A `#[decycle]` trait method with a return-position `impl Trait`, under the default
  `support_infinite_cycle = true`, is now rejected **up-front during module processing** with an
  actionable error that names the method and trait, instead of an `abort!` fired deep in re-entry
  codegen (which could leave a raw solver error alongside it). RPITIT is a genuine limitation of the
  ranked re-entry engine: full-height re-entry needs a nameable `fn(..) -> T` fn-pointer alias, and
  `fn(..) -> impl Trait` is `E0562`. Return a concrete or boxed type (e.g. `Box<dyn Trait>`), or set
  `support_infinite_cycle = false`. **Bounded mode is unchanged** — it builds no re-entry, so RPITIT
  there stays a plain rustc property (a diverging rank floor infers the hidden type as `()`).

## [0.4.0] — never published

> This version number was staged in-tree but **never released**: no `v0.4.0` git tag
> exists and crates.io went straight from 0.3.0 to 0.5.0. The changes below shipped as
> part of 0.5.0.

### Advisory

**Every release ≤ 0.3.0 is unsound at default settings**: with
`support_infinite_cycle = true` (the default), any recursion deeper than
`recurse_level` jumps through an incorrectly-transmuted pointer and crashes
(SIGSEGV). None of them has been yanked, so if you pin one, set
`support_infinite_cycle = false`. 0.5.0 and later do not have this defect.

### Changed — unbounded shim replaced

- New thread-local, fingerprinted `type_name`-keyed registry; the floor re-enters
  the original impl at **full height** through a generated re-entry fn. The only
  depth ceiling is the OS call stack.
- Registration is idempotent and register-before-descend: `recurse_level = 1` now
  works for any cycle width (was: needed `width + 1`, and still crashed past it).
- Generic methods are keyed **per instantiation** (incl. `impl Trait` args and
  phantom generics, which previously didn't even compile — E0283).
- `unsafe fn` / `extern "C" fn` methods, elided ref returns, unsized targets
  (`impl Ca for str`), and `?Sized` params now work in unbounded mode.
- Methods returning `Self::Assoc`/GATs now compile and can be driven past the
  floor from outside the cycle; consuming such projections *inside* cycle
  bodies remains unsupported.
- Residual unregisterable floors **fail closed** with an actionable, isolated panic
  (never memory unsafety): a generic method's first descent past the floor, bare
  type-param cyclic bounds (`impl<T: Cb> Ca for Wrap<T>`), and heterogeneous
  side-bound cycles. *Correction:* this entry originally claimed the backstop also kept
  *closure-keyed* floors sound. The 2026-08-04 audit disproved that — the backstop only
  checks that a key is present, not that it is correct, so a nested descent (or an entry
  left behind by a panicked one) could make the floor call the wrong closure's fn, up to a
  SIGSEGV from safe code. Closure instantiation is now rejected outright; see the
  Unreleased section.
- `recurse_level = 0` is a clean compile error. The previously-disabled 6-trait
  dense-cycle test now passes in both modes. `support_infinite_cycle = false`
  is unchanged (zero-cost, `unimplemented!` at the limit).

### Fixed — pre-existing ranked-trait machinery

- `#[decycle] use path::T as R;` no longer silently drops the renamed trait's impls,
  and cross-edge calls to the renamed trait's methods resolve correctly (was E0034).
- Trait-level `const` generic parameters on a `#[decycle]` trait are now supported
  (previously E0747 in generated code; method-level const generics already worked).
- Non-cyclic multi-segment `where`-bounds (e.g. `Self: ::core::fmt::Debug`) are no
  longer stripped; defaulted trait methods no longer cause E0046.
- `self::`-qualified and two-segment `Trait::method` references are rewritten like
  bare names; same-named `#[decycle]` traits in one crate no longer collide (E0428).
- `mut`-pattern method params and GAT delegation fixed; renamed-crate detection now
  matches the name passed as `#[decycle(decycle = ::my_rename)]` (it no longer reads the
  consumer's `Cargo.toml`); `super::super::` paths, trait aliases, and `Fn(...)`-sugar
  bounds now get clean compile errors instead of misbehavior or panics.
- `allowed_paths` on a `#[decycle]` module is now a clean compile error (previously
  silently ignored); the associated-constraint bound diagnostic now states what is
  accepted (`Self` or the impl's own type parameters) instead of an inaccurate
  "non-local type" claim.

### Packaging

- `decycle` / `decycle-macro` / `decycle-impl` versioned in lockstep at 0.4.0;
  `rust-version = "1.71"` — the floor for any `syn 2.0`-based proc-macro crate, set by the
  latest `syn` / `quote` / `unicode-ident`. Down from a would-be 1.87 by switching to
  `type-leak 0.7` (backed by `safegraph`, MSRV 1.56) from `type-leak 0.6` (backed by
  `gotgraph`, empirical MSRV 1.87), and by dropping the `toml` dependency (renamed-crate
  detection no longer parses the consumer's `Cargo.toml`).
