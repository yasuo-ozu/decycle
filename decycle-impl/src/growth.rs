//! Reject value-level instantiation growth: a cyclic trait method that reborrows its own by-value
//! generic parameter at the recursive call.
//!
//! ```ignore
//! #[decycle] pub trait Eval {
//!     fn eval<S: Src>(src: S, depth: u32) -> u32;   // S is taken BY VALUE
//! }
//! impl Eval for A where B: Eval {
//!     fn eval<S: Src>(mut src: S, depth: u32) -> u32 {
//!         <B as Eval>::eval(&mut src, depth - 1)    // ← instantiates at `&mut S`
//!     }
//! }
//! ```
//!
//! `A::eval::<S>` calls `B::eval::<&mut S>`, which calls `A::eval::<&mut &mut S>`, and so on. The
//! engines break the obligation cycle, but the set of instantiations is infinite. No program in
//! this class compiles, as with the non-regular where-bound `ranked::finalize` rejects. Left alone,
//! rustc reports a recursion limit, an E0275 against an unrelated blanket impl, or an ICE. None of
//! these names decycle, the growing parameter, or the fix.
//!
//! # What it detects
//!
//! Detection is syntactic and narrow, because a false positive rejects a working program. All of
//! these must hold:
//!
//! 1. the impl's self type is a cycle member;
//! 2. the method has a method-level generic type parameter (or an argument-position `impl Trait`)
//!    taken by value;
//! 3. the body calls the cycle's own trait method: the same name, through a path naming a routed
//!    trait or `Self` (`<B as Eval>::eval(..)`, `Self::eval(..)`), or through a receiver rooted at
//!    `self` or a cycle member (`self.eval(..)`, `B.eval(..)`). So the callee's parameter at that
//!    position is the same by-value generic;
//! 4. the argument there is `&expr` or `&mut expr` whose root binding is tainted: the parameter
//!    itself, or a local whose initialiser is rooted at it.
//!
//! Condition 4 accepts `eval(&mut local_buf, ..)`, whose type is fixed. Condition 3 accepts a call
//! to a method that takes `&mut S`, or to another trait's method or a free function of that name.
//!
//! Known gaps (false negatives; rustc still reports its own error):
//!
//! * recursion across methods (`A::f` into `B::g` and back);
//! * a call through a type (`B::eval(..)`) or a local receiver (`let b = B; b.eval(..)`). An
//!   inherent method of the same name could shadow the trait method there;
//! * wrappers other than references (`Wrap(src)`);
//! * taint through a `match` or `if let` binding, or an initialiser not rooted at the parameter.
//!
//! # Escape hatch
//!
//! Taint follows `let` chains through method calls, because `let s = src.into_src();` is common.
//! But a method's return type need not involve the receiver (`let n = src.tick();` may be `u32`).
//! A type annotation that names no method generic settles it: `let n: u32 = src.tick();` is not
//! tainted. So every false positive can be fixed in one line, and the diagnostic says so.

use crate::analysis;
use std::collections::HashSet;
use syn::visit::Visit;
use syn::{
    Expr, ExprPath, FnArg, Ident, ImplItem, Item, ItemMod, Pat, Path, Signature, Stmt, Type,
};

/// What a call site must name for its callee to be the cycle's own trait method (condition 3).
struct Callees {
    /// Idents of the traits `#[decycle]` routes through this module. A path segment naming one
    /// (`<B as Eval>::eval(..)`) names the trait method itself. A bad marker argument list is not
    /// reported here: the engine rejects it when it takes the markers.
    routed_traits: HashSet<String>,
    /// The cycle members' type names, so a receiver spelled as one (`B.eval(..)`) is recognised.
    members: HashSet<String>,
}

/// Reject any value-level instantiation growth in `module`. The growth defeats both engines, so
/// both call this first.
pub(crate) fn check_value_generic_growth(module: &ItemMod, decycle: &Path) -> syn::Result<()> {
    let Some((_, items)) = module.content.as_ref() else {
        return Ok(());
    };
    let cyclic = cycle_member_names(module, decycle);
    if cyclic.is_empty() {
        return Ok(());
    }
    let callees = Callees {
        routed_traits: analysis::module_routes(module, decycle)
            .map(|(_, routed)| routed.iter().map(Ident::to_string).collect())
            .unwrap_or_default(),
        members: cyclic.clone(),
    };
    for item in items {
        let Item::Impl(im) = item else { continue };
        if im.trait_.is_none() {
            continue;
        }
        // Only a bare or `self::` self type names a member, as in the member set. A path
        // (`crate::other::Out`) or a qualified-self type (`<Q as P>::Out`) is no member, whatever
        // its last segment.
        if !crate::names::local_type_head_ident(&im.self_ty)
            .is_some_and(|id| cyclic.contains(&id.to_string()))
        {
            continue;
        }
        for ii in &im.items {
            if let ImplItem::Fn(f) = ii {
                check_method(&f.sig, &f.block, &callees)?;
            }
        }
    }
    Ok(())
}

/// The cycle members' type names. Empty when there is no cycle.
fn cycle_member_names(module: &ItemMod, decycle: &Path) -> HashSet<String> {
    use safegraph::graph::Graph;
    let graph = analysis::cyclic_subgraph(&analysis::analyze_module(module, decycle));
    graph.nodes().map(|n| n.to_string()).collect()
}

/// The positions of `sig`'s arguments typed by value as one of the method's own generic type
/// parameters, with the binding ident when the pattern is a plain `x` or `mut x`. Indices are
/// into `sig.inputs`, so a receiver takes index 0.
fn by_value_generic_args(sig: &Signature) -> Vec<(usize, Option<Ident>)> {
    let own: HashSet<String> = sig
        .generics
        .type_params()
        .map(|p| p.ident.to_string())
        .collect();
    let mut out = Vec::new();
    for (i, input) in sig.inputs.iter().enumerate() {
        let FnArg::Typed(pt) = input else { continue };
        let hit = match &*pt.ty {
            // Argument-position `impl Trait` is an anonymous method generic.
            Type::ImplTrait(_) => true,
            Type::Path(tp) => {
                tp.qself.is_none()
                    && tp.path.segments.len() == 1
                    && own.contains(&tp.path.segments[0].ident.to_string())
            }
            _ => false,
        };
        if hit {
            let bind = match &*pt.pat {
                Pat::Ident(pi) => Some(pi.ident.clone()),
                _ => None,
            };
            out.push((i, bind));
        }
    }
    out
}

/// Peel a place expression down to its root identifier: `&mut *s.inner` → `s`.
///
/// Only projections are peeled. A call, macro or struct literal makes a fresh value whose type need
/// not involve the parameter, so it gives `None`. This strict form is used on the flagged argument.
///
/// With `derived`, method-call receivers and `.await` are peeled too. This is only used to spread
/// taint along `let` chains (`let s = src.into_src();`).
fn root_ident(mut e: &Expr, derived: bool) -> Option<&Ident> {
    loop {
        e = match e {
            Expr::Path(p) if p.qself.is_none() && p.path.segments.len() == 1 => {
                return Some(&p.path.segments[0].ident)
            }
            Expr::Paren(x) => &x.expr,
            Expr::Group(x) => &x.expr,
            Expr::Field(x) => &x.base,
            Expr::Index(x) => &x.expr,
            Expr::Reference(x) => &x.expr,
            Expr::Try(x) => &x.expr,
            Expr::MethodCall(x) if derived => &x.receiver,
            Expr::Await(x) if derived => &x.base,
            Expr::Unary(u) if matches!(u.op, syn::UnOp::Deref(_)) => &u.expr,
            _ => return None,
        };
    }
}

/// Whether `ty` names any of `generics`. An annotated local is tainted only when its annotation
/// names a method generic.
fn mentions_any(ty: &Type, generics: &HashSet<String>) -> bool {
    struct V<'a>(&'a HashSet<String>, bool);
    impl<'ast> Visit<'ast> for V<'_> {
        fn visit_ident(&mut self, i: &'ast Ident) {
            if self.0.contains(&i.to_string()) {
                self.1 = true;
            }
        }
    }
    let mut v = V(generics, false);
    v.visit_type(ty);
    v.1
}

/// Grow the tainted set (bindings whose type derives from a by-value generic parameter) over the
/// body's `let` statements, to a fixpoint. Returns the tainted names and the locals among them.
fn tainted_bindings(
    block: &syn::Block,
    seeds: &[Ident],
    generics: &HashSet<String>,
) -> (HashSet<String>, HashSet<String>) {
    let mut taint: HashSet<String> = seeds.iter().map(|i| i.to_string()).collect();
    // Tainted locals, not parameters: the diagnostic offers the annotation hatch only for these.
    let mut derived: HashSet<String> = HashSet::new();
    // A later `let` may depend on an earlier one, so iterate.
    loop {
        let before = taint.len();
        collect_lets(block, &mut taint, &mut derived, generics);
        if taint.len() == before {
            return (taint, derived);
        }
    }
}

fn collect_lets(
    block: &syn::Block,
    taint: &mut HashSet<String>,
    derived: &mut HashSet<String>,
    generics: &HashSet<String>,
) {
    struct V<'a> {
        taint: &'a mut HashSet<String>,
        derived: &'a mut HashSet<String>,
        generics: &'a HashSet<String>,
    }
    impl<'ast> Visit<'ast> for V<'_> {
        fn visit_stmt(&mut self, s: &'ast Stmt) {
            if let Stmt::Local(local) = s {
                // syn models the annotation in `let x: T = ..` as `Pat::Type`.
                let (name, ann) = match &local.pat {
                    Pat::Ident(pi) => (Some(&pi.ident), None),
                    Pat::Type(pt) => match &*pt.pat {
                        Pat::Ident(pi) => (Some(&pi.ident), Some(&*pt.ty)),
                        _ => (None, None),
                    },
                    _ => (None, None),
                };
                if let (Some(name), Some(init)) = (name, &local.init) {
                    // An annotation that names no method generic states a fixed type: opt out.
                    let annotated_fixed = ann.is_some_and(|t| !mentions_any(t, self.generics));
                    if !annotated_fixed
                        && root_ident(&init.expr, true)
                            .is_some_and(|r| self.taint.contains(&r.to_string()))
                    {
                        self.taint.insert(name.to_string());
                        self.derived.insert(name.to_string());
                    }
                }
            }
            syn::visit::visit_stmt(self, s);
        }
    }
    V {
        taint,
        derived,
        generics,
    }
    .visit_block(block);
}

fn check_method(sig: &Signature, block: &syn::Block, callees: &Callees) -> syn::Result<()> {
    let by_value = by_value_generic_args(sig);
    if by_value.is_empty() {
        return Ok(());
    }
    let seeds: Vec<Ident> = by_value.iter().filter_map(|(_, b)| b.clone()).collect();
    if seeds.is_empty() {
        // No nameable binding (a destructuring pattern), so a reborrow of it cannot be told
        // apart. Stay quiet.
        return Ok(());
    }
    let own_generics: HashSet<String> = sig
        .generics
        .type_params()
        .map(|p| p.ident.to_string())
        .collect();
    let (taint, derived) = tainted_bindings(block, &seeds, &own_generics);
    let positions: HashSet<usize> = by_value.iter().map(|(i, _)| *i).collect();

    struct V<'a> {
        name: &'a Ident,
        positions: &'a HashSet<usize>,
        taint: &'a HashSet<String>,
        derived: &'a HashSet<String>,
        callees: &'a Callees,
        found: Option<(&'a Expr, bool)>,
    }
    impl<'a> V<'a> {
        /// `args[j]` occupies `sig.inputs[base + j]`.
        fn scan(
            &mut self,
            args: &'a syn::punctuated::Punctuated<Expr, syn::Token![,]>,
            base: usize,
        ) {
            for (j, a) in args.iter().enumerate() {
                if !self.positions.contains(&(base + j)) {
                    continue;
                }
                // Only a reference grows. Passing the value on keeps the same `S`.
                let Expr::Reference(r) = a else { continue };
                let Some(root) = root_ident(&r.expr, false) else {
                    continue;
                };
                if self.taint.contains(&root.to_string()) && self.found.is_none() {
                    self.found = Some((a, self.derived.contains(&root.to_string())));
                }
            }
        }

        /// Whether this path call names the cycle's own trait method (condition 3). Only a path
        /// naming a trait, or `Self`, proves the callee has the trait's signature. A bare path is
        /// a free function. A type-rooted path (`B::eval`) may be an inherent method.
        fn path_names_trait_method(&self, p: &ExprPath) -> bool {
            if !p
                .path
                .segments
                .last()
                .is_some_and(|s| &s.ident == self.name)
            {
                return false;
            }
            let owner = match &p.qself {
                // `<B as Eval>::eval(..)`: the last segment before `>` names the trait.
                Some(q) => match q.position.checked_sub(1) {
                    Some(ix) => p.path.segments.get(ix),
                    // `<B>::eval(..)`: no trait named at all.
                    None => return false,
                },
                // `Eval::eval(..)`, `Self::eval(..)`, `path::to::Eval::eval(..)`.
                None => match p.path.segments.len().checked_sub(2) {
                    Some(ix) => p.path.segments.get(ix),
                    None => return false,
                },
            };
            owner.is_some_and(|s| {
                s.ident == "Self" || self.callees.routed_traits.contains(&s.ident.to_string())
            })
        }

        /// Whether the receiver is `self` (or a projection of it) or a cycle member (`B.eval(..)`).
        fn receiver_reaches_cycle(&self, receiver: &Expr) -> bool {
            root_ident(receiver, false)
                .is_some_and(|id| id == "self" || self.callees.members.contains(&id.to_string()))
        }
    }
    impl<'ast> Visit<'ast> for V<'ast> {
        fn visit_expr(&mut self, e: &'ast Expr) {
            match e {
                // A path call is UFCS: its arguments line up one-to-one with the callee's
                // inputs, receiver included.
                Expr::Call(c) => {
                    if let Expr::Path(p) = &*c.func {
                        if self.path_names_trait_method(p) {
                            self.scan(&c.args, 0);
                        }
                    }
                }
                // `x.eval(a, b)` — the receiver is `x`, so `args[0]` is `sig.inputs[1]`.
                Expr::MethodCall(mc)
                    if &mc.method == self.name && self.receiver_reaches_cycle(&mc.receiver) =>
                {
                    self.scan(&mc.args, 1)
                }
                _ => {}
            }
            syn::visit::visit_expr(self, e);
        }
    }

    let mut v = V {
        name: &sig.ident,
        positions: &positions,
        taint: &taint,
        derived: &derived,
        callees,
        found: None,
    };
    v.visit_block(block);

    if let Some((call, via_local)) = v.found {
        let name = &sig.ident;
        // `new_spanned`, so the caret covers the whole `&mut src`. A single `Span` of a
        // multi-token expression collapses to its first token.
        return Err(syn::Error::new_spanned(
            call,
            format!(
                "decycle: this recursive call reborrows `{name}`'s own by-value generic parameter, so \
                 each level instantiates it one `&mut` deeper (`{name}::<S>` → `{name}::<&mut S>` → \
                 `{name}::<&mut &mut S>` → …). The obligation cycle is breakable; this instantiation \
                 cycle is not — the growth is in the monomorphisation, and no engine can close it \
                 (rustc reports it as \"reached the recursion limit while instantiating\", or as an \
                 E0275 against whatever blanket impl `&mut _` needs).\n\
                 \n\
                 Take the parameter by reference instead, so the recursive call reborrows to the SAME \
                 type and `S` is a fixed point:\n\
                 \n    fn {name}<S: ..>(arg: &mut S, ..)      // signature\n\
                 \n    {name}(&mut *arg, ..)                  // recursive call\n\
                 \n\
                 If the by-value signature is part of a public API, keep it as a provided entry point \
                 that delegates once to the by-reference method. Erasing the parameter behind one \
                 fixed type (`&mut dyn Trait`) also closes it, at the cost of virtual dispatch.{}",
                if via_local {
                    "\n\nThis was reached through a local derived from the parameter. If that local's \
                     type does NOT in fact involve the parameter, give it an explicit type annotation \
                     (`let x: ConcreteType = ..`) and this check will accept it."
                } else {
                    ""
                }
            ),
        ));
    }
    Ok(())
}
