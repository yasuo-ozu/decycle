#![cfg_attr(not(feature = "std"), no_std)]
#![doc(html_logo_url = "https://raw.githubusercontent.com/yasuo-ozu/decycle/main/decycle.png")]
#![doc(html_favicon_url = "https://raw.githubusercontent.com/yasuo-ozu/decycle/main/decycle.png")]
#![doc = include_str!("README.md")]

#[cfg(feature = "unroll_traits")]
#[doc(hidden)]
pub use decycle_macro::__finalize;

#[cfg(feature = "flatten_bounds")]
#[doc(hidden)]
pub use decycle_macro::__flatten_bounds;

/// Re-export of the [`announce`](https://docs.rs/announce) crate, which `#[decycle]` on a trait
/// outside a module uses.
#[cfg(feature = "announce")]
pub use announce;

/// The obligation graph of a set of impls (`analyze_items`, or `analyze_announced` from announce
/// data), for macro authors who feed it to `unroll_traits::process_module_with_graph`,
/// `wrap_types::process_module_with_graph` or `flatten_bounds::process_module_with_graph`.
/// `analyze_announced` and the announce data it reads need the `flatten_bounds` feature too.
#[cfg(feature = "api")]
pub use decycle_impl::analysis;
/// The programmatic API of the **`flatten_bounds`** engine (`#[decycle(flatten_bounds)]`), for
/// macro authors. Needs the `flatten_bounds` feature too.
#[cfg(all(feature = "api", feature = "flatten_bounds"))]
pub use decycle_impl::flatten_bounds;
/// The programmatic API of the default **`unroll_traits`** engine, for macro authors. Most users
/// want the [`macro@decycle`] attribute instead. Needs the `unroll_traits` feature too.
#[cfg(all(feature = "api", feature = "unroll_traits"))]
pub use decycle_impl::ranked as unroll_traits;
/// The programmatic API of the **`wrap_types`** engine (`#[decycle(wrap_types)]`), for macro
/// authors.
#[cfg(feature = "api")]
pub use decycle_impl::structural as wrap_types;

/// The old name of [`unroll_traits`], kept for one more release.
///
/// rustc warns where this module itself is named (`use decycle::ranked;`,
/// `use decycle::ranked::*;`), but not for a path through it to an item
/// (`decycle::ranked::process_module`).
#[cfg(all(feature = "api", feature = "unroll_traits"))]
#[deprecated(note = "renamed `decycle::unroll_traits`")]
pub mod ranked {
    pub use decycle_impl::ranked::*;
}

/// The old name of [`wrap_types`], kept for one more release.
///
/// rustc warns where this module itself is named (`use decycle::structural;`,
/// `use decycle::structural::*;`), but not for a path through it to an item
/// (`decycle::structural::process_module`).
#[cfg(feature = "api")]
#[deprecated(note = "renamed `decycle::wrap_types`")]
pub mod structural {
    pub use decycle_impl::structural::*;
}

/// Attribute macro that rewrites a module to break circular trait obligations. The crate
/// documentation is the full guide.
///
/// # Three engines
///
/// On a module, `#[decycle]` uses one of three engines. Each is named by what it does to break the
/// cycle:
///
/// - the default **`unroll_traits`** engine (`#[decycle]`, or `#[decycle(unroll_traits)]`): it
///   copies each trait once per depth level, and each copy calls the level below. A thread-local
///   re-entry registry carries a call past the last level at run time. It is behind the
///   `unroll_traits` Cargo feature, which is on by default;
/// - the **`wrap_types`** engine (`#[decycle(wrap_types)]`): it wraps each type of the cycle in a
///   `#[repr(transparent)]` twin, and moves the impl onto the twin. It uses layout casts, and
///   emits nothing for run time;
/// - the **`flatten_bounds`** engine (`#[decycle(flatten_bounds)]`), after the `coinduction` crate:
///   it follows each bound through the impls of the module, the rules of its trait and the impls of
///   announced types, and replaces each bound on a cycle by the bounds that the cycle needs. It
///   peels nothing, and emits only your impls with new `where` clauses. It is behind the
///   `flatten_bounds` Cargo feature, which is on by default.
///
/// The crate documentation compares the first two under *Two algorithms*, and describes the third
/// under *The flatten-bounds engine*. The `unroll_traits` and `wrap_types` engines need the whole
/// cycle in one inline `#[decycle]` module; the flatten-bounds engine can also follow it through
/// the announced types of other modules. Mark each trait of the cycle, either with `#[decycle]` on
/// its definition or with a `#[decycle] use` of a trait defined elsewhere.
///
/// ```rust
/// # use decycle::decycle;
/// // This annotation is required to be used within #[decycle] module
/// #[decycle]
/// trait A {
///     fn a(&self) -> ::core::primitive::usize;
/// }
///
/// #[decycle]
/// mod cycle {
///     // Trait defined out of the module
///     #[decycle]
///     use super::A;
///
///     // Direct definition
///     #[decycle]
///     trait B {
///         fn b(&self) -> usize;
///     }
///
///     struct Left(usize);
///     struct Right(usize);
///
///     impl A for Left
///     where
///         Right: B,
///     {
///         fn a(&self) -> usize {
///             self.0 + 1
///         }
///     }
///
///     impl B for Right
///     where
///         Left: A,
///     {
///         fn b(&self) -> usize {
///             self.0 + 1
///         }
///     }
/// }
/// # fn main() {}
/// ```
///
/// ## Attribute Arguments
///
/// - **Module**:
///   - `#[decycle::decycle(unroll_traits | wrap_types | flatten_bounds, module = path, recurse_level = N, support_infinite_cycle = true|false, decycle = path)]`
///   - `unroll_traits`: use the default engine. Writing it is optional. Without the `unroll_traits`
///     feature, a module that does not name another engine is an error.
///   - `wrap_types`: use the `wrap_types` engine. It cannot be combined with `unroll_traits`,
///     `recurse_level` or `support_infinite_cycle`. Its old name, `structural`, still works, with
///     a deprecation warning.
///   - `flatten_bounds`: use the flatten-bounds engine. It cannot be combined with `unroll_traits`,
///     `wrap_types`, `recurse_level` or `support_infinite_cycle`. Without the `flatten_bounds`
///     feature, it is an error.
///   - `module`: the absolute path of the annotated module (`crate::path::to::m`). See below.
///   - `recurse_level`: expansion depth (default 10, at least 1). `unroll_traits` only.
///   - `support_infinite_cycle`: let recursion go past the floor (default true). `unroll_traits`
///     only.
///   - `decycle`: override the path used to refer to this crate.
/// - **Trait** (outside a `#[decycle]` module):
///   - `#[decycle::decycle(decycle = path)]`: announces the trait with
///     [`#[announce]`](https://docs.rs/announce), so that `#[decycle] use` can bring it into a
///     module from any crate. Paths in the trait must be absolute, except std prelude names. See
///     also [`check`].
///   - `meta = decycle::rules((<pattern>) => { <predicates> }, ...)`, an option of
///     [`#[announce]`](https://docs.rs/announce): the rules of the trait, which the flatten-bounds
///     engine follows a bound through, as in `(Vec<$t:ty>) => { $t: Size }`.
/// - **Type** (in a `#[decycle(flatten_bounds)]` module):
///   - [`#[announce]`](https://docs.rs/announce) on a struct, enum or union: its announcement
///     carries its impls of the module's traits, and another `#[decycle(flatten_bounds)]` module
///     follows the bounds on it after `#[decycle] use path::Type;`.
///
/// The crate documentation describes each argument in detail.
///
/// ### The module's own path (`module = path`)
///
/// The engines read a cycle participant only by its bare (or `self::`) name. A path such as
/// `crate::m::Term` is the opt-out. But an item that [`#[announce]`](https://docs.rs/announce)
/// reads elsewhere must spell every path absolutely. `module = path` solves this: write bare names,
/// and once the cycle is solved, decycle spells the module's own types and traits as `path::X` in
/// the items it emits as written.
///
/// ```rust
/// #[decycle::decycle(module = crate::ast)]
/// pub mod ast {
///     #[decycle]
///     pub trait Eval {
///         fn eval(&self) -> i32;
///     }
///
///     // Emitted as `::std::boxed::Box<crate::ast::Term>`, which `#[announce]` accepts.
///     #[decycle::announce::announce(announce = ::decycle::announce)]
///     pub enum Expr {
///         Add(::std::boxed::Box<Term>, ::std::boxed::Box<Term>),
///         One,
///     }
///
///     pub enum Term {
///         Paren(Box<Expr>),
///         Lit(i32),
///     }
///
///     impl Eval for Expr
///     where
///         Term: Eval,
///     {
///         fn eval(&self) -> i32 {
///             match self {
///                 Expr::Add(a, b) => a.eval() + b.eval(),
///                 Expr::One => 1,
///             }
///         }
///     }
///
///     impl Eval for Term
///     where
///         Expr: Eval,
///     {
///         fn eval(&self) -> i32 {
///             match self {
///                 Term::Paren(e) => e.eval(),
///                 Term::Lit(n) => *n,
///             }
///         }
///     }
/// }
/// # fn main() {
/// #     use ast::{Eval, Expr, Term};
/// #     let e = Expr::Add(Box::new(Term::Lit(2)), Box::new(Term::Paren(Box::new(Expr::One))));
/// #     assert_eq!(e.eval(), 3);
/// # }
/// ```
///
/// ### Impl where-clause bounds
///
/// In an impl inside a `#[decycle]` module, an associated-type constraint on a `#[decycle]` trait
/// must bound `Self` or one of the impl's own type parameters. This is rejected:
///
/// ```rust,compile_fail
/// # use decycle::decycle;
/// #[decycle]
/// pub trait MyTrait<'a> {
///     type Assoc;
/// }
///
/// #[decycle]
/// mod m {
///     #[decycle]
///     use super::MyTrait;
///
///     pub struct MyStruct<T>(::core::marker::PhantomData<T>);
///
///     impl<'a, T> MyTrait<'a> for MyStruct<T>
///     where
///         (): MyTrait<'a, Assoc = T>,
///     {
///         type Assoc = T;
///     }
/// }
/// # fn main() {}
/// ```
///
/// ### Recursion limits
///
/// `recurse_level` (at least 1) is the number of ranks the `unroll_traits` engine builds at compile
/// time.
/// What happens when recursion goes deeper depends on `support_infinite_cycle`:
///
/// - `true` (the default): the floor calls the original impl again through a fn pointer kept in a
///   thread-local registry, so depth is limited only by the stack. A few shapes cannot be
///   registered and panic at the floor instead; the crate documentation lists them. A cyclic
///   method instantiated with a closure or `async` block panics on its first call, with a message
///   that contains "anonymous type". Pass a named function, cast a non-capturing closure to a
///   function pointer (`f as fn(_) -> _`), or use `support_infinite_cycle = false`.
/// - `false`: nothing is emitted for run time (zero cost). A call deeper than `recurse_level`
///   panics with "decycle: cycle limit reached".
///
/// ## Unsupported shapes
///
/// The `unroll_traits` and `wrap_types` engines reject these with an error on the item. The
/// flatten-bounds engine leaves the items of an impl as written, so it accepts `async fn` and
/// return-position `impl Trait`. It follows a wrapped bound through an impl of the module, a rule
/// of the trait or an impl of an announced type, and through nothing else. It does not break a
/// cycle between the types of two modules.
///
/// - `async fn`: return a boxed future (`-> Pin<Box<dyn Future<Output = ..>>>`) instead;
/// - return-position `impl Trait`: declare an associated type and return it
///   (`type Output; fn m(&self) -> Self::Output`), or return a concrete or boxed type;
/// - a *wrapped* cyclic bound `Box<Stmt>: Tr` without a blanket `impl<T: Tr> Tr for Box<T>`;
/// - a cross-module cycle, or a foreign trait implemented for a *foreign* type.
pub use decycle_macro::decycle;

/// Checks at its definition that a trait can take part in a `#[decycle]` cycle.
///
/// Without it, the error appears in the `#[decycle]` module that uses the trait. Write it among the
/// options of `#[announce]`. It rejects:
///
/// - a method with return-position `impl Trait`;
/// - an `async fn` method;
/// - a default on a generic parameter (`trait Tr<T = u8>`). Only the `unroll_traits` engine has
///   this rule: `decycle::check(wrap_types)` skips it.
///
/// `decycle::check(unroll_traits)` is the same as `decycle::check`. `decycle::check(structural)`,
/// the old name of `decycle::check(wrap_types)`, still works, with a deprecation warning.
///
/// ```compile_fail
/// #[decycle::announce::announce(announce = ::decycle::announce, decycle::check)]
/// pub trait Bad {
///     fn items(&self) -> impl ::core::iter::Iterator<Item = u8>;
/// }
/// ```
pub use decycle_macro::check;

/// Runtime fn-pointer registry backing unbounded `support_infinite_cycle` re-entry.
#[cfg(feature = "unroll_traits")]
#[doc(hidden)]
pub mod __reentry {
    /// FNV-1a offset basis: the seed of every generated fingerprint fold.
    pub const FP_SEED: u64 = 0xcbf29ce484222325;

    const FP_PRIME: u64 = 0x100000001b3;

    /// Fold one type's layout into a fingerprint (FNV-style, deterministic).
    pub const fn fp_fold(acc: u64, size: usize, align: usize) -> u64 {
        let acc = (acc ^ (size as u64)).wrapping_mul(FP_PRIME);
        (acc ^ (align as u64)).wrapping_mul(FP_PRIME)
    }

    /// Fold one const-generic value (cast to `u64`; wider values truncate) into a fingerprint.
    pub const fn fp_fold_word(acc: u64, w: u64) -> u64 {
        (acc ^ w).wrapping_mul(FP_PRIME)
    }

    /// The registry. Only this part needs `std`.
    #[cfg(feature = "std")]
    mod imp {
        use std::any::type_name;
        use std::cell::RefCell;
        use std::collections::HashMap;

        // The value is a `*const ()`, not a `usize`: a fn pointer cast through an integer loses its
        // provenance, and calling it is undefined behavior (miri reports it). A raw pointer is fine
        // here because the map never leaves its thread.
        thread_local! {
            static REG: RefCell<HashMap<(&'static str, u64), *const ()>> = RefCell::new(HashMap::new());
            /// Undo log for [`Registration`]. Each registration appends the entry it replaced; a
            /// guard keeps only its index into this log. This keeps the guard at 8 bytes: a deep
            /// descent holds one guard per frame, and bigger guards overflow the stack first.
            static UNDO: RefCell<Vec<Undo>> = const { RefCell::new(Vec::new()) };
        }

        type Undo = ((&'static str, u64), Option<*const ()>);

        /// Restores the entries replaced in one registration scope when it drops, also on unwind.
        /// [`scope`] returns it, and the generated prologue holds it for the rest of the body.
        ///
        /// Keys can collide: two same-layout closures in one function share a `type_name`.
        /// Without the restore, a nested descent could overwrite the slot, and the outer frame's
        /// floor would call the wrong fn (wrong results, or a segfault).
        ///
        /// An entry that *created* its slot stays after the drop, on purpose. A bare-param
        /// `impl<T: Cb> Ca for Wrap<T>` is unbounded only once an earlier call has registered its
        /// floor, and a call after a fail-closed panic reuses what that descent registered.
        #[must_use = "displaced entries are only restored when this guard drops; binding it to `_` \
                      drops it immediately and re-opens the wrong-fn window it exists to close"]
        pub struct Registration {
            /// Length of `UNDO` when this scope opened. Records from this index on belong to the
            /// scope. One guard covers all of a frame's registrations, to save stack.
            mark: usize,
        }

        impl Drop for Registration {
            fn drop(&mut self) {
                let mark = self.mark;
                // Roll back to the mark, not just one record, so any drop order works: tuple fields
                // drop front to back, locals back to front, and the generated code has both.
                loop {
                    // `try_with`: a call can run from a TLS destructor, after the registry is gone.
                    let rec = match UNDO.try_with(|u| {
                        let mut log = u.borrow_mut();
                        if log.len() > mark {
                            log.pop()
                        } else {
                            None
                        }
                    }) {
                        Ok(Some(rec)) => rec,
                        _ => return,
                    };
                    // `None`: that registration created its slot. Leave it (see the type docs).
                    if let (key, Some(prev)) = rec {
                        let _ = REG.try_with(|reg| {
                            reg.borrow_mut().insert(key, prev);
                        });
                    }
                }
            }
        }

        /// Whether this `type_name` names exactly one type. rustc names every closure and `async`
        /// block in a function `{{closure}}`, so two of them would share a key. Other names
        /// (named fns, fn pointers, named types) are unique.
        fn key_is_nameable(name: &str) -> bool {
            !name.contains("{{closure}}")
        }

        /// Panics if this key is not unique. It fires on the first registration or lookup of a
        /// closure-instantiated method, not only on a real collision, so the failure is
        /// deterministic.
        ///
        /// It is a runtime check because stable Rust cannot do it at compile time: `type_name` is
        /// not const-stable, `TypeId` needs `'static`, and release builds merge identical fns, so
        /// fn addresses cannot tell two closures apart.
        fn assert_key_encodable(key: &'static str) {
            assert!(
                key_is_nameable(key),
                "decycle: this method was instantiated with an anonymous type (a closure or `async` \
                 block), which cannot be encoded as a re-entry registry key: rustc names every \
                 closure in a function `{{{{closure}}}}`, so two of them in one function collide and \
                 the floor would call the wrong one. Pass a named function, coerce to a function \
                 pointer (`f as fn(_) -> _`), or set `support_infinite_cycle = false`. \
                 Offending key: {}",
                key
            );
        }

        /// Opens a registration scope. Each [`register`] call made while the returned
        /// [`Registration`] is alive is rolled back when it drops, also on unwind.
        pub fn scope() -> Registration {
            let mark = UNDO.try_with(|u| u.borrow().len()).unwrap_or(usize::MAX);
            Registration { mark }
        }

        /// Registers the re-entry fn for key `(K, fp)` on this thread, in the innermost open
        /// [`scope`]. Call it only inside a scope: outside one, its undo record is never reclaimed.
        pub fn register<K: ?Sized>(fp: u64, f: *const ()) {
            assert_key_encodable(type_name::<K>());
            let key = (type_name::<K>(), fp);
            let prev = REG
                .try_with(|reg| reg.borrow_mut().insert(key, f))
                .ok()
                .flatten();
            let _ = UNDO.try_with(|u| u.borrow_mut().push((key, prev)));
        }

        /// Looks up the re-entry fn for key `(K, fp)`. The `RefCell` borrow ends before the
        /// not-registered panic can fire.
        pub fn lookup<K: ?Sized>(fp: u64) -> *const () {
            assert_key_encodable(type_name::<K>());
            let found = REG
                .try_with(|reg| reg.borrow().get(&(type_name::<K>(), fp)).copied())
                .ok()
                .flatten();
            found.expect(
                "decycle: re-entry fn not registered before the floor was reached. This floor's \
                 key had no same-instantiation frame run on this thread's descent first — e.g. a \
                 generic method reached from a NON-generic caller, so no scope on the way down \
                 could name its type argument (a cross edge from a caller declaring the same \
                 generics is registered from that caller's prologue, and does not land here), or \
                 an impl whose cyclic bound targets a bare type parameter. Increase recurse_level. \
                 (This can also fire when the call runs from a thread-local destructor, after the \
                 registry for this thread has already been torn down.)",
            )
        }
    }

    /// Never implemented: its name is the error message when the `std` feature is off.
    ///
    /// The registry is a `thread_local!` map, so unbounded re-entry needs `std`. Without this
    /// trait, the error would name an internal module and say nothing useful. The bound sits on the
    /// `K` parameter of `register` and `lookup`, so it is checked where the generated code calls
    /// them; a bound on a concrete type would fire in this crate, for every user. Bounded mode
    /// (`support_infinite_cycle = false`) never calls these.
    #[cfg(not(feature = "std"))]
    pub trait UnboundedReentryRequiresTheDecycleStdFeature {}

    #[cfg(not(feature = "std"))]
    mod imp {
        use super::UnboundedReentryRequiresTheDecycleStdFeature;

        pub struct Registration;

        /// Not gated: `register` already reports the error, once.
        pub fn scope() -> Registration {
            Registration
        }

        pub fn register<K: ?Sized + UnboundedReentryRequiresTheDecycleStdFeature>(
            _fp: u64,
            _f: *const (),
        ) {
        }

        pub fn lookup<K: ?Sized + UnboundedReentryRequiresTheDecycleStdFeature>(
            _fp: u64,
        ) -> *const () {
            core::ptr::null()
        }
    }

    pub use imp::{lookup, register, scope, Registration};
}

#[doc(hidden)]
#[cfg(feature = "api")]
pub use decycle_impl::proc_macro_error;
