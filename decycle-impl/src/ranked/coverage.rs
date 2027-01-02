//! Make sure that a run past the floor finds its re-entry fn, or reject the cycle at compile time.
//!
//! A frame registers a re-entry fn only where the registration compiles: the registering impl must
//! state every side bound the registered impl reaches, and an impl must match the registered type
//! for every value of the registering impl's parameters (`reachable_side_bounds`). Where it cannot,
//! the registration is left out. That alone is harmless: another frame on the way down may register
//! the same fn, at the same instantiation. But the floor, entered from a frame one rank above it,
//! finds only what frames registered before it. If some descent from a public entry at
//! `recurse_level` reaches the floor with no frame on the way registering the key it looks up, that
//! run panics when it is the first on its thread to get there ("re-entry fn not registered").
//!
//! `analyze` follows every such descent, and does two things with it:
//!
//! * It adds registrations (`Coverage`). A frame registers the types further down the cycle that
//!   some frame reaches unregistered, where it can (`extra`). And the final impl of an impl whose
//!   ranked frames cannot register their own `Self: T` registers it on entry.
//! * It reports each call through which some descent still finds no re-entry fn, with what the
//!   frame making the call is missing.
//!
//! What a frame calls one rank down:
//!
//! * each cyclic `where`-bound, and the supertraits of its trait on the same type when the body
//!   may call their methods;
//! * through a bound on a type whose impl has a bare-param cyclic bound (a wrapper), each type that
//!   impl's bounds reach, one rank further down per bound, as `wrapper::Planner` plans the chain;
//! * its own `Self`, through the rank-lowered `Self` bound, and `Self`'s ranked supertraits, when
//!   its body may call them (`SelfCalls`).
//!
//! A descent is read backwards from the frame that reaches the floor, with the types unified both
//! ways: a caller's bound may name the callee more generally than its impl's header does, or less.
//! The key each frame registers is compared with the floor's at the instantiation the descent
//! fixes. So a frame that registers the same impl at another instantiation does not count.
//!
//! A public entry at a wrapper that a bound names (`Tr::f(&Box::new(expr))` with `Box<Expr>: Tr`)
//! runs only wrapper frames down to the types below it, which register nothing. Its final impl
//! registers its own key and those of the types its bare-param bounds reach, one rank down
//! (`entry_param_targets`). Such an entry is followed too (`EntryInto`), from the chain of the
//! bound that names it.
//!
//! Not followed: a public entry at a wrapper's instantiation that no module bound names
//! (`impl<T: Cb> Ca for Wrap<T>` entered as `Wrap<Wrap<Wrap<Leaf>>>`), and the method-level shapes.
//! These are the documented limits of the registry (a closure, a generic method reached from a
//! non-generic caller, a bare-param impl entered where no bound names it). A floor one rank below
//! such an entry is covered all the same, by the final impl's registrations.

use super::*;
use std::collections::BTreeMap;

/// What `analyze` adds to the registrations the finalize pass emits.
#[derive(Default)]
pub(super) struct Coverage {
    /// By `(trait, index among its trait's impls)`: what the impl's frames register besides rule 2.
    extra: HashMap<(String, usize), Vec<CyclicBound>>,
    /// The impls whose final delegating impl registers their own `Self: T` on entry, because their
    /// ranked frames cannot (rule 1's gate fails).
    entry: HashSet<(String, usize)>,
}

impl Coverage {
    /// What the frames of the `ix`-th impl of `trait_` register besides rule 2.
    pub(super) fn extra(&self, trait_: &Ident, ix: usize) -> &[CyclicBound] {
        self.extra
            .get(&(trait_.to_string(), ix))
            .map_or(&[], Vec::as_slice)
    }

    /// Whether the final impl of the `ix`-th impl of `trait_` registers its own `Self: T`.
    pub(super) fn registers_on_entry(&self, trait_: &Ident, ix: usize) -> bool {
        self.entry.contains(&(trait_.to_string(), ix))
    }
}

/// A chain through wrappers deeper than this is not followed further. Real chains need a few.
const CHAIN_CAP: usize = 256;

/// A descent search that visits more states than this gives up, and the call is reported.
const STATES_CAP: usize = 100_000;

/// How many levels above `recurse_level` an error looks for one at which the call is safe.
const HINT_LEVELS: usize = 8;

/// Decide the registrations `Coverage` adds, and report every call through which a run past the
/// floor finds no re-entry fn. Only with `support_infinite_cycle`: without it, the floor panics by
/// design.
pub(super) fn analyze(
    in_order: &[&(ItemTrait, usize, Vec<ItemImpl>)],
    table: &Table,
    settled: &wrapper::Settled,
    recurse_level: usize,
) -> Coverage {
    // The table does not change here, so the registration check's walks can be kept.
    let _walks = WalkCache::hold();
    let heads = cycle_self_heads(table);
    let mut nodes: Vec<Node> = in_order
        .iter()
        .flat_map(|(trait_, _, impls)| {
            impls
                .iter()
                .enumerate()
                .map(move |(index, im)| (trait_, index, im))
        })
        .map(|(trait_, index, im)| Node::new(trait_, index, im, table, settled, &heads))
        .collect();
    let mut coverage = Coverage::default();
    for node in &mut nodes {
        if !node.bare && !node.rule1 {
            // Its final impl registers its own `Self: T` on entry (the bare-param prologue).
            coverage.entry.insert(node.key());
            node.entry_regs.push(node.header.clone());
        }
    }
    let callers = callers(&nodes);
    let entries = entries_into(&nodes);

    // The calls whose floor key the calling frame does not register itself.
    let open: Vec<(usize, usize)> = nodes
        .iter()
        .enumerate()
        .flat_map(|(y, node)| (0..node.calls.len()).map(move |c| (y, c)))
        .filter(|&(y, c)| {
            let (node, call) = (&nodes[y], &nodes[y].calls[c]);
            let reached = nodes
                .iter()
                .any(|x| may_unify(&call.key, node.nvars, &x.header, x.nvars));
            let through_wrapper = call
                .above
                .iter()
                .any(|&(a, r)| r == recurse_level && !node.calls[a].on_entry.contains(&call.key));
            reached
                && ((call.dist <= recurse_level
                    && !node.regs.contains(&call.key)
                    && !(call.dist == recurse_level && node.entry_regs.contains(&call.key)))
                    || through_wrapper)
        })
        .collect();

    // Those that some descent reaches with no frame registering their key. Let each frame
    // register what they need further down the cycle, where it can.
    let open: Vec<(usize, usize)> = open
        .into_iter()
        .filter(|&(y, c)| {
            matches!(
                search(&nodes, &callers, &entries, y, c, recurse_level),
                Verdict::Uncovered(_)
            )
        })
        .collect();
    let open_keys: Vec<(Term, usize)> = open
        .iter()
        .map(|&(y, c)| (nodes[y].calls[c].key.clone(), nodes[y].nvars))
        .collect();
    for node in &mut nodes {
        let extra = further_down(node, table, &open_keys);
        for cb in &extra {
            node.regs.push(
                node.reader()
                    .obligation(&cb.trait_ident, &cb.target, &cb.targs),
            );
        }
        if !extra.is_empty() {
            coverage.extra.insert(node.key(), extra);
        }
    }
    let aliases = Aliases::of(&heads);
    let mut reported: HashSet<(usize, usize)> = HashSet::new();
    for (y, c) in open {
        // Registered by what `further_down` added, if `search` finds it covered now.
        let Verdict::Uncovered(witness) = search(&nodes, &callers, &entries, y, c, recurse_level)
        else {
            continue;
        };
        // The lowest level above `recurse_level` from which every level up to `HINT_LEVELS` further
        // is covered. Each level is searched once, `recurse_level + HINT_LEVELS` first: every
        // window holds it.
        let hint_for = |nodes: &[Node]| {
            let mut covered: Vec<Option<bool>> = vec![None; 2 * HINT_LEVELS];
            let mut at = |l: usize| {
                *covered[l - recurse_level - 1].get_or_insert_with(|| {
                    matches!(search(nodes, &callers, &entries, y, c, l), Verdict::Covered)
                })
            };
            if !at(recurse_level + HINT_LEVELS) {
                return None;
            }
            (recurse_level + 1..=recurse_level + HINT_LEVELS)
                .find(|&level| (level..=level + HINT_LEVELS).all(&mut at))
        };
        if let Some((wy, wa)) = witness.as_ref().and_then(|w| w.wrapper) {
            if !reported.insert((wy, usize::MAX - nodes[wy].calls[wa].origin)) {
                continue;
            }
            let hint = hint_for(&nodes);
            report_entry(
                &nodes[wy],
                &nodes[wy].calls[wa],
                &nodes[y].calls[c],
                hint,
                &aliases,
            );
            continue;
        }
        // A wrapper's frames run only below a frame that names the wrapper, and its `Self` is a
        // type of that frame's chain. So the error goes to the bound that names it: the first call
        // up the descent from a frame that is no wrapper.
        let (ry, rc) = match &witness {
            Some(w) if nodes[y].bare && nodes[y].calls[c].via_self => w
                .calls
                .iter()
                .copied()
                .find(|&(n, _)| !nodes[n].bare)
                .unwrap_or((y, c)),
            _ => (y, c),
        };
        if !reported.insert((ry, nodes[ry].calls[rc].origin)) {
            continue;
        }
        let hint = hint_for(&nodes);
        let entry = witness.map(|w| &nodes[w.entry]);
        report(
            &nodes[ry],
            &nodes[ry].calls[rc],
            entry,
            hint,
            table,
            &aliases,
        );
    }
    coverage
}

/// One impl taken over, as the descent search reads it. Its type and const parameters are the
/// variables `0..nvars` of every `Term` it holds.
struct Node<'a> {
    trait_: &'a ItemTrait,
    index: usize,
    im: &'a ItemImpl,
    vars: HashMap<String, usize>,
    nvars: usize,
    /// `Tr: Self<args>`, the key of this impl's own floor.
    header: Term,
    /// It has a cyclic bound on a bare type parameter: a wrapper.
    bare: bool,
    /// Its ranked frames register its own `Self: T` (rule 1).
    rule1: bool,
    /// What each of its ranked frames registers.
    regs: Vec<Term>,
    /// What its final impl registers on a public entry.
    entry_regs: Vec<Term>,
    /// What its frames call one rank down or more.
    calls: Vec<Call>,
    /// Where the calls come from, for the error: `Call::origin` indexes it.
    origins: Vec<Origin>,
    self_calls: SelfCalls,
    /// The call sites that may be on `Self`, for the error.
    self_sites: Vec<SelfSite>,
}

/// A call a frame makes: the key of the floor it reaches when the frame stands `dist` ranks above
/// the floor.
struct Call {
    key: Term,
    dist: usize,
    /// Through the rank-lowered `Self` bound.
    via_self: bool,
    origin: usize,
    /// The obligation, as the impl spells it.
    obligation: (Ident, Type, Vec<GenericArgument>),
    /// The wrappers of the same chain above it: `(call, ranks from it to this one)`. A public entry
    /// at one of them reaches this type through wrapper frames only.
    above: Vec<(usize, usize)>,
    /// Should a run enter the cycle at this type, what its final impl registers: its own key, and
    /// the types of the chain its bare-param bounds reach, one rank down.
    on_entry: Vec<Term>,
}

/// What a call comes from.
enum Origin {
    /// A cyclic bound of the impl.
    Bound(Box<CyclicBound>),
    /// A call on `Self`.
    SelfCall,
}

impl<'a> Node<'a> {
    fn new(
        trait_: &'a ItemTrait,
        index: usize,
        im: &'a ItemImpl,
        table: &Table,
        settled: &wrapper::Settled,
        heads: &HashSet<Ident>,
    ) -> Self {
        let vars: HashMap<String, usize> = im
            .generics
            .params
            .iter()
            .filter_map(|p| match p {
                GenericParam::Type(t) => Some(t.ident.to_string()),
                GenericParam::Const(c) => Some(c.ident.to_string()),
                GenericParam::Lifetime(_) => None,
            })
            .enumerate()
            .map(|(i, name)| (name, i))
            .collect();
        let mut node = Node {
            trait_,
            index,
            im,
            nvars: vars.len(),
            vars,
            header: Term::App(String::new(), Vec::new()),
            bare: impl_has_bare_param_cyclic_bound(im, table),
            rule1: rule1_registration_ok(trait_, im, table),
            regs: Vec::new(),
            entry_regs: Vec::new(),
            calls: Vec::new(),
            origins: Vec::new(),
            self_calls: SelfCalls::None,
            self_sites: Vec::new(),
        };
        (node.self_calls, node.self_sites) = SelfCalls::of(trait_, im, table, heads);
        let own_targs = impl_trait_args(im);
        node.header = node
            .reader()
            .obligation(&trait_.ident, &im.self_ty, &own_targs);
        if node.bare {
            // The bare-param prologue of its final impl.
            node.entry_regs.push(node.header.clone());
        }
        let mut regs = Vec::new();
        if node.rule1 {
            regs.push(node.header.clone());
        }
        for sup in supertrait_targets(trait_, im, table) {
            if sup.ok {
                regs.push(
                    node.reader()
                        .obligation(&sup.trait_ident, &im.self_ty, &sup.targs),
                );
            }
        }
        for cb in rule2_targets(im, table, settled) {
            regs.push(
                node.reader()
                    .obligation(&cb.trait_ident, &cb.target, &cb.targs),
            );
        }
        node.regs = regs;

        let mut calls: Vec<Call> = Vec::new();
        let body = Body::of(im);
        for cb in cyclic_where_bounds(im, table) {
            let origin = node.origins.len();
            // Past `recurse_level` too: a public entry at a wrapper of the chain reaches types
            // further down than the frame naming it does.
            let entries = chain(im, &cb, table, heads, usize::MAX);
            // The call each entry of the chain became.
            let mut call_of: Vec<Option<usize>> = vec![None; entries.len()];
            for (
                k,
                ChainEntry {
                    trait_ident: tr,
                    ty,
                    targs,
                    dist,
                    root_super,
                    ..
                },
            ) in entries.iter().cloned().enumerate()
            {
                // A supertrait method, called on the bound's type only by name.
                if root_super && !body.may_call(&tr, table) {
                    continue;
                }
                let key = node.reader().obligation(&tr, &ty, &targs);
                // A part whose type is not taken apart (a projection: `<H as Delims>::Open`) has
                // no ranked impl: a call through it fails to compile (E0277) rather than meet a
                // floor.
                if dist > 1
                    && matches!(&key, Term::App(_, args) if matches!(args[0], Term::Opaque(..)))
                {
                    continue;
                }
                call_of[k] = Some(calls.len());
                calls.push(Call {
                    on_entry: vec![key.clone()],
                    key,
                    dist,
                    via_self: false,
                    origin,
                    obligation: (tr, ty, targs),
                    above: Vec::new(),
                });
            }
            // A public entry at a wrapper of the chain runs only wrapper frames down to the types
            // below it, which register nothing. Its final impl registers its own key and the
            // types its bare-param bounds reach.
            for (k, e) in entries.iter().enumerate() {
                let Some(ck) = call_of[k] else {
                    continue;
                };
                let mut at = e.parent;
                while let Some(a) = at {
                    if let Some(ca) = call_of[a] {
                        let r = e.dist - entries[a].dist;
                        calls[ck].above.push((ca, r));
                    }
                    at = entries[a].parent;
                }
                if let Some(cp) = e.parent.and_then(|a| call_of[a]) {
                    if e.via_param {
                        let key = calls[ck].key.clone();
                        calls[cp].on_entry.push(key);
                    }
                }
            }
            node.origins.push(Origin::Bound(Box::new(cb)));
        }
        if node.self_calls != SelfCalls::None {
            let origin = node.origins.len();
            node.origins.push(Origin::SelfCall);
            let mut targets = vec![(trait_.ident.clone(), own_targs.clone())];
            targets.extend(all_ranked_supers(trait_, &own_targs, table));
            for (tr, targs) in targets {
                calls.push(Call {
                    key: node.reader().obligation(&tr, &im.self_ty, &targs),
                    dist: 1,
                    via_self: true,
                    origin,
                    obligation: (tr, im.self_ty.as_ref().clone(), targs),
                    above: Vec::new(),
                    on_entry: Vec::new(),
                });
            }
        }
        node.calls = calls;
        node
    }

    fn key(&self) -> (String, usize) {
        (self.trait_.ident.to_string(), self.index)
    }

    fn reader(&self) -> Reader<'_> {
        Reader { vars: &self.vars }
    }
}

/// The ranked supertraits of `trait_` at the instantiation `targs`, transitively.
fn all_ranked_supers(
    trait_: &ItemTrait,
    targs: &[GenericArgument],
    table: &Table,
) -> Vec<(Ident, Vec<GenericArgument>)> {
    let mut out: Vec<(Ident, Vec<GenericArgument>)> = Vec::new();
    let mut todo = wrapper::ranked_supers(trait_, targs, table);
    while let Some((sup, sargs)) = todo.pop() {
        if out.iter().any(|(s, _)| s == &sup) {
            continue;
        }
        if let Some((sup_trait, _, _)) = table.get(&sup) {
            todo.extend(wrapper::ranked_supers(sup_trait, &sargs, table));
        }
        out.push((sup, sargs));
    }
    out
}

/// The floors a frame of `im` reaches through its cyclic bound `cb`: the bound's own, at one rank
/// down, and the supertraits of its trait on the same type. Through a type whose impl has a
/// bare-param cyclic bound (a wrapper: `impl<X: Loop, Y: Loop> Loop for (X, Y)`), also each type
/// that impl's bounds on its parameters reach, one rank further down per bound. The frames of such
/// an impl register nothing of their own. A type whose impl has no bare-param bound is a frame of
/// its own, whose calls its own `Node` holds.
///
/// A bare parameter of `im`, or `Self`, is not followed: the caller chooses it.
///
/// Each type comes with the rank distance from `im`'s frame, and whether it is a supertrait of the
/// bound's own trait on the bound's own type, which `im`'s body calls only by name. Further down,
/// a supertrait of a type that a wrapper's impl reaches is followed only when that impl's body may
/// call its methods.
fn chain(
    im: &ItemImpl,
    cb: &CyclicBound,
    table: &Table,
    heads: &HashSet<Ident>,
    max_dist: usize,
) -> Vec<ChainEntry> {
    let own = crate::names::type_param_idents(&im.generics);
    let mut out: Vec<ChainEntry> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut todo = vec![(
        cb.trait_ident.clone(),
        cb.target.clone(),
        cb.targs.clone(),
        1,
        false,
        None,
        false,
        None,
    )];
    // The body of each wrapper impl reached, by its index in `impls`.
    let mut bodies: HashMap<(String, usize), Body> = HashMap::new();
    while let Some((tr, ty, targs, dist, root_super, parent, via_param, caller)) = todo.pop() {
        if dist > max_dist || seen.len() >= CHAIN_CAP {
            continue;
        }
        if !seen.insert(format!(
            "{}|{}|{}|{}",
            tr,
            quote!(#ty),
            quote!(#(#targs),*),
            dist
        )) {
            continue;
        }
        if matches!(
            ranked_target(&ty, heads, &own),
            Some(Target::Param | Target::SelfType)
        ) {
            continue;
        }
        let Some((trait_, _, impls)) = table.get(&tr) else {
            continue;
        };
        let here = out.len();
        for (sup, sargs) in wrapper::ranked_supers(trait_, &targs, table) {
            // The wrapper impl whose frame reached this type calls it by its body.
            let called = caller.as_ref().map_or(true, |k: &(String, usize)| {
                bodies.get(k).map_or(true, |b| b.may_call(&sup, table))
            });
            if called {
                todo.push((
                    sup,
                    ty.clone(),
                    sargs,
                    dist,
                    dist == 1,
                    parent,
                    false,
                    caller.clone(),
                ));
            }
        }
        for (ix, cand) in impls.iter().enumerate() {
            if !head_may_match(cand, &ty) || !impl_has_bare_param_cyclic_bound(cand, table) {
                continue;
            }
            let vars = crate::names::type_param_idents(&cand.generics);
            let Some(subst) = crate::unify::unify_obligation(
                &vars,
                &cand.self_ty,
                &impl_trait_args(cand),
                &ty,
                &targs,
            ) else {
                continue;
            };
            if vars.iter().any(|v| !subst.contains_key(&v.to_string())) {
                continue;
            }
            let at = (tr.to_string(), ix);
            bodies.entry(at.clone()).or_insert_with(|| Body::of(cand));
            // What the wrapper's final impl registers on entry, besides its own `Self: T`.
            let on_entry: Vec<String> = entry_param_targets(cand, table)
                .iter()
                .map(|e| format!("{}|{}", e.trait_ident, quote!(#{&e.target})))
                .collect();
            for (target, rtr, rargs, _) in wrapper::cyclic_requirements(cand, table, heads) {
                if !wrapper::mentions(&target, &vars) && !wrapper::mentions_self(&target) {
                    continue; // the same at every instantiation: the impl's own `Node` has it
                }
                let registered_on_entry =
                    on_entry.contains(&format!("{}|{}", rtr, quote!(#target)));
                let target = crate::unify::substitute(
                    &subst_bare_self_in_type(&target, &cand.self_ty),
                    &subst,
                );
                todo.push((
                    rtr,
                    target,
                    apply_targs_subst(&rargs, &subst),
                    dist + 1,
                    false,
                    Some(here),
                    registered_on_entry,
                    Some(at.clone()),
                ));
            }
        }
        out.push(ChainEntry {
            trait_ident: tr,
            ty,
            targs,
            dist,
            root_super,
            parent,
            via_param,
        });
    }
    out
}

/// One type `chain` reaches.
#[derive(Clone)]
struct ChainEntry {
    trait_ident: Ident,
    ty: Type,
    targs: Vec<GenericArgument>,
    dist: usize,
    /// A supertrait of the bound's trait, on the bound's type.
    root_super: bool,
    /// The wrapper whose impl's bounds reach it, by its index among the entries: a supertrait
    /// shares its type's.
    parent: Option<usize>,
    /// The parent wrapper's final impl registers it on a public entry (`entry_param_targets`).
    via_param: bool,
}

/// What `node`'s frames can register further down the cycle that one of the `open` calls (each
/// key with its impl's variable count) may need: each obligation its own chain reaches through the
/// cyclic bounds and supertraits, one-way matched as the registration check matches it. Each must
/// pass the registration check, and name no lifetime the register-once fn cannot declare.
///
/// Not for a bare-param impl, and not through one: its real bound on the parameter is stripped from
/// the register-once fn, so a registration that needs it at one of `node`'s parameters fails
/// (E0277). Rule 1 skips such an impl for the same reason.
fn further_down(node: &Node, table: &Table, open: &[(Term, usize)]) -> Vec<CyclicBound> {
    if node.bare {
        return Vec::new();
    }
    let declared: HashSet<String> = node
        .im
        .generics
        .lifetimes()
        .map(|l| l.lifetime.to_string())
        .collect();
    let mut out = Vec::new();
    for (tr, ty, targs) in reachable_obligations(node, table) {
        let key = node.reader().obligation(&tr, &ty, &targs);
        if node.regs.contains(&key) || !open.iter().any(|(o, n)| may_unify(&key, node.nvars, o, *n))
        {
            continue;
        }
        let mut binder: Vec<GenericParam> = Vec::new();
        let mut nameable = true;
        for l in lifetimes_in(&ty, &targs) {
            let name = l.to_string();
            if name.starts_with("'__dcl_hr_") {
                if !binder.iter().any(|b| quote!(#b).to_string() == name) {
                    binder.push(GenericParam::Lifetime(LifetimeParam::new(l)));
                }
            } else if !(declared.contains(&name) || l.ident == "static" || l.ident == "_") {
                nameable = false;
            }
        }
        if nameable && reachable_side_bounds_ok(node.im, &ty, &tr, &targs, table) {
            out.push(CyclicBound {
                binder,
                target: ty,
                trait_ident: tr,
                targs,
            });
        }
    }
    out
}

/// Every obligation that `node`'s own reaches through the cyclic bounds and the ranked supertraits
/// of impls with no bare-param cyclic bound, in `node`'s terms, first reached first. One that a
/// bare-param impl matches is left out.
fn reachable_obligations(node: &Node, table: &Table) -> Vec<(Ident, Type, Vec<GenericArgument>)> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    let mut todo = std::collections::VecDeque::from([(
        node.trait_.ident.clone(),
        node.im.self_ty.as_ref().clone(),
        impl_trait_args(node.im),
    )]);
    while let Some((tr, ty, targs)) = todo.pop_front() {
        if seen.len() >= REACHABLE_OBLIGATIONS_CAP
            || !seen.insert(format!("{}|{}|{}", tr, quote!(#ty), quote!(#(#targs),*)))
        {
            continue;
        }
        let Some((trait_, _, impls)) = table.get(&tr) else {
            continue;
        };
        let mut next = Vec::new();
        let mut wrapper = false;
        for cand in impls.iter().filter(|cand| head_may_match(cand, &ty)) {
            let vars = crate::names::type_param_idents(&cand.generics);
            let Some(subst) = crate::unify::unify_obligation(
                &vars,
                &cand.self_ty,
                &impl_trait_args(cand),
                &ty,
                &targs,
            ) else {
                continue;
            };
            wrapper |= impl_has_bare_param_cyclic_bound(cand, table);
            if vars.iter().any(|v| !subst.contains_key(&v.to_string())) {
                continue;
            }
            for cb in cyclic_where_bounds(cand, table) {
                next.push((
                    cb.trait_ident,
                    crate::unify::substitute(&cb.target, &subst),
                    apply_targs_subst(&cb.targs, &subst),
                ));
            }
        }
        if wrapper {
            continue;
        }
        for (sup, sargs) in wrapper::ranked_supers(trait_, &targs, table) {
            todo.push_back((sup, ty.clone(), sargs));
        }
        todo.extend(next);
        out.push((tr, ty, targs));
    }
    out
}

/// The lifetimes `ty` and `targs` name, `'static` and `'_` included.
fn lifetimes_in(ty: &Type, targs: &[GenericArgument]) -> Vec<Lifetime> {
    struct V(Vec<Lifetime>);
    impl<'ast> syn::visit::Visit<'ast> for V {
        fn visit_lifetime(&mut self, l: &'ast Lifetime) {
            self.0.push(l.clone());
        }
    }
    let mut v = V(Vec::new());
    syn::visit::Visit::visit_type(&mut v, ty);
    for a in targs {
        syn::visit::Visit::visit_generic_argument(&mut v, a);
    }
    v.0
}

/// For each node, the calls of every node that may reach its floor: `(caller, call index)`.
fn callers(nodes: &[Node]) -> Vec<Vec<(usize, usize)>> {
    let mut out = vec![Vec::new(); nodes.len()];
    for (w, node) in nodes.iter().enumerate() {
        for (c, call) in node.calls.iter().enumerate() {
            for (x, target) in nodes.iter().enumerate() {
                if may_unify(&call.key, node.nvars, &target.header, target.nvars) {
                    out[x].push((w, c));
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// The descent search.
// ---------------------------------------------------------------------------------------------

/// What `search` found for one call.
enum Verdict {
    /// Every descent that reaches the floor through the call passes a frame registering its key.
    Covered,
    /// Some descent does not: this one, when the search can tell.
    Uncovered(Option<Witness>),
}

/// A descent that reaches a floor with no frame registering its key.
struct Witness {
    /// The node of its public entry.
    entry: usize,
    /// Its calls, from the one that reaches the floor up: `(node, index of the call)`.
    calls: Vec<(usize, usize)>,
    /// When it enters at a wrapper a bound names: the node of the bound, and the wrapper's call.
    wrapper: Option<(usize, usize)>,
}

/// A public entry at a wrapper that a bound of `node` names (its call `wrapper`), which reaches a
/// frame of another node through wrapper frames only, by the call `reach`, `r` ranks down.
struct EntryInto {
    node: usize,
    wrapper: usize,
    reach: usize,
    r: usize,
}

/// For each node, the public entries at wrappers that may reach one of its frames.
fn entries_into(nodes: &[Node]) -> Vec<Vec<EntryInto>> {
    let mut out: Vec<Vec<EntryInto>> = (0..nodes.len()).map(|_| Vec::new()).collect();
    for (w, node) in nodes.iter().enumerate() {
        for (c, call) in node.calls.iter().enumerate() {
            for &(a, r) in &call.above {
                for (x, target) in nodes.iter().enumerate() {
                    if !target.bare
                        && may_unify(&call.key, node.nvars, &target.header, target.nvars)
                    {
                        out[x].push(EntryInto {
                            node: w,
                            wrapper: a,
                            reach: c,
                            r,
                        });
                    }
                }
            }
        }
    }
    out
}

/// A state of the search, by depth and key.
type At = (usize, String);

/// One frame of a descent read backwards: a frame of `node`, with its parameters, the key of the
/// floor below, and the keys registered on the way that the frames further up may still make the
/// floor's.
#[derive(Clone)]
struct State {
    node: usize,
    params: Vec<Term>,
    floor: Term,
    pending: Vec<Term>,
    /// The frame reached the floor's side through its `Self` call.
    via_self: bool,
}

/// Whether every descent that reaches the floor through call `c` of node `y`, from a public entry
/// at `recurse_level`, passes a frame that registers the floor's key.
///
/// Reads each descent backwards, one layer per rank: the frames that may stand at that rank, each
/// with the instantiation the frames below fix. A frame reaches its callee through one call site,
/// and a site goes through one bound. So an impl whose body has a single call of the cycle's methods
/// (`SelfCalls::OnlyOwn`) calls itself only on a descent that does nothing else below it.
fn search(
    nodes: &[Node],
    callers: &[Vec<(usize, usize)>],
    entries: &[Vec<EntryInto>],
    y: usize,
    c: usize,
    recurse_level: usize,
) -> Verdict {
    let node = &nodes[y];
    let call = &node.calls[c];
    // A public entry at a wrapper `recurse_level` ranks above the floor, in the call's own chain:
    // only wrapper frames run between them.
    for &(a, r) in &call.above {
        if r == recurse_level && !node.calls[a].on_entry.contains(&call.key) {
            return Verdict::Uncovered(Some(Witness {
                entry: y,
                calls: vec![(y, c)],
                wrapper: Some((y, a)),
            }));
        }
    }
    let start = State {
        node: y,
        params: (0..node.nvars).map(Term::Var).collect(),
        floor: call.key.clone(),
        pending: node.regs.clone(),
        via_self: call.via_self,
    };
    // Ordered, so that the descent an error names does not depend on hashing.
    let mut layers: BTreeMap<usize, BTreeMap<String, State>> = BTreeMap::new();
    // For each state reached, by depth and key: the state below it, and the call that led down.
    let mut below: HashMap<At, (At, (usize, usize))> = HashMap::new();
    let Some((key, state)) = settle(start) else {
        return Verdict::Covered;
    };
    layers.entry(call.dist).or_default().insert(key, state);
    let mut visited = 0usize;
    // The descent from the state at `at` down to the floor: its calls, from the floor up.
    let descent = |below: &HashMap<At, (At, (usize, usize))>, mut at: At| {
        let mut calls = Vec::new();
        while let Some((next, link)) = below.get(&at) {
            calls.push(*link);
            at = next.clone();
        }
        calls.push((y, c));
        calls.reverse();
        calls
    };
    while let Some((depth, layer)) = layers.pop_first() {
        for (key, state) in layer {
            visited += 1;
            if visited > STATES_CAP {
                return Verdict::Uncovered(None);
            }
            let here = &nodes[state.node];
            if depth < recurse_level {
                // A public entry at a wrapper, whose wrapper frames reach this frame.
                if let Some(e) = entered_through_wrapper(
                    nodes,
                    &entries[state.node],
                    &state,
                    depth,
                    recurse_level,
                ) {
                    return Verdict::Uncovered(Some(Witness {
                        entry: e.node,
                        calls: descent(&below, (depth, key)),
                        wrapper: Some((e.node, e.wrapper)),
                    }));
                }
            }
            if depth == recurse_level {
                // A public entry: its final impl's registrations count too. A bare-param impl
                // entered at an instantiation no module bound names is the registry's documented
                // limit, so a descent from one is not followed.
                if here.bare {
                    continue;
                }
                let entry_regs = here
                    .entry_regs
                    .iter()
                    .map(|k| instantiate(k, &state.params));
                if !entry_regs
                    .chain(state.pending.iter().cloned())
                    .any(|k| k == state.floor)
                {
                    return Verdict::Uncovered(Some(Witness {
                        entry: state.node,
                        calls: descent(&below, (depth, key)),
                        wrapper: None,
                    }));
                }
                continue;
            }
            for &(w, ci) in &callers[state.node] {
                let caller = &nodes[w];
                let up = &caller.calls[ci];
                if up.via_self
                    && w == state.node
                    && caller.self_calls == SelfCalls::OnlyOwn
                    && !state.via_self
                {
                    continue; // its one call site is the one that went down elsewhere
                }
                let at = depth + up.dist;
                if at > recurse_level {
                    continue;
                }
                if let Some(next) = step(&state, here, caller, w, up) {
                    if let Some((next_key, next)) = settle(next) {
                        if let std::collections::btree_map::Entry::Vacant(slot) =
                            layers.entry(at).or_default().entry(next_key.clone())
                        {
                            below.insert((at, next_key), ((depth, key.clone()), (w, ci)));
                            slot.insert(next);
                        }
                    }
                }
            }
        }
    }
    Verdict::Covered
}

/// A public entry at a wrapper among `entries` that reaches the frame `state` stands for, `depth`
/// ranks above the floor, with neither its final impl nor a frame on the way registering the
/// floor's key.
fn entered_through_wrapper<'e>(
    nodes: &[Node],
    entries: &'e [EntryInto],
    state: &State,
    depth: usize,
    recurse_level: usize,
) -> Option<&'e EntryInto> {
    let here = &nodes[state.node];
    let base = vars_of(state);
    entries.iter().find(|e| {
        if e.r != recurse_level - depth {
            return false;
        }
        let by = &nodes[e.node];
        let mut u = Unifier::default();
        u.fresh(base + by.nvars);
        if !u.unify(
            &shift(&by.calls[e.reach].key, base),
            &instantiate(&here.header, &state.params),
        ) {
            return false;
        }
        let floor = u.resolve(&state.floor);
        !by.calls[e.wrapper]
            .on_entry
            .iter()
            .map(|k| u.resolve(&shift(k, base)))
            .chain(state.pending.iter().map(|k| u.resolve(k)))
            .any(|k| k == floor)
    })
}

/// The frame of `caller` (node `w`) whose call `up` reached the frame `state` stands for, or
/// `None` when the call cannot reach it.
fn step(state: &State, here: &Node, caller: &Node, w: usize, up: &Call) -> Option<State> {
    let base = vars_of(state);
    let mut u = Unifier::default();
    u.fresh(base + caller.nvars);
    if !u.unify(
        &shift(&up.key, base),
        &instantiate(&here.header, &state.params),
    ) {
        return None;
    }
    let params = (0..caller.nvars)
        .map(|i| u.resolve(&Term::Var(base + i)))
        .collect();
    let pending = state
        .pending
        .iter()
        .map(|k| u.resolve(k))
        .chain(caller.regs.iter().map(|k| u.resolve(&shift(k, base))))
        .collect();
    Some(State {
        node: w,
        params,
        floor: u.resolve(&state.floor),
        pending,
        via_self: up.via_self,
    })
}

/// `state` in canonical form, with its key, or `None` when a key registered on the way is the
/// floor's. Keys that can no longer become the floor's are dropped.
fn settle(mut state: State) -> Option<(String, State)> {
    if state.pending.contains(&state.floor) {
        return None;
    }
    let n = vars_of(&state);
    let floor = state.floor.clone();
    state.pending.retain(|k| {
        let mut u = Unifier::default();
        u.fresh(n);
        u.unify(k, &floor)
    });
    let mut seen = HashSet::new();
    state.pending.retain(|k| seen.insert(k.clone()));
    // Number the variables by first appearance.
    let mut order: HashMap<usize, usize> = HashMap::new();
    for t in state
        .params
        .iter()
        .chain(std::iter::once(&state.floor))
        .chain(&state.pending)
    {
        t.each_var(&mut |v| {
            let next = order.len();
            order.entry(v).or_insert(next);
        });
    }
    let rename = |t: &Term| t.map_vars(&|v| Term::Var(order[&v]));
    state.params = state.params.iter().map(rename).collect();
    state.floor = rename(&state.floor);
    state.pending = state.pending.iter().map(rename).collect();
    let key = format!(
        "{}|{}|{:?}|{:?}|{:?}",
        state.node, state.via_self, state.params, state.floor, state.pending
    );
    Some((key, state))
}

/// One more than the highest variable `state` names.
fn vars_of(state: &State) -> usize {
    let mut n = 0;
    for t in state
        .params
        .iter()
        .chain(std::iter::once(&state.floor))
        .chain(&state.pending)
    {
        t.each_var(&mut |v| n = n.max(v + 1));
    }
    n
}

/// `t`, in its node's variables, with each variable `i` replaced by `params[i]`.
fn instantiate(t: &Term, params: &[Term]) -> Term {
    t.map_vars(&|v| params[v].clone())
}

/// `t` with each variable moved up by `base`.
fn shift(t: &Term, base: usize) -> Term {
    t.map_vars(&|v| Term::Var(v + base))
}

/// Whether `a` (variables `0..an`) and `b` (its own variables, renamed apart from `a`'s) may be
/// the same.
fn may_unify(a: &Term, an: usize, b: &Term, bn: usize) -> bool {
    let mut u = Unifier::default();
    u.fresh(an + bn);
    u.unify(a, &shift(b, an))
}

// ---------------------------------------------------------------------------------------------
// Types as terms.
// ---------------------------------------------------------------------------------------------

/// A type, or an obligation `Tr: Self<args>`, as the descent search reads it. Lifetimes are left
/// out: the registry erases them.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum Term {
    /// A parameter of some frame on the descent.
    Var(usize),
    /// A head and its arguments: `Vec<1>` and `[u8]`, `&` and `[T]`, `(2)` and `[A, B]`, or `Tr:`
    /// and `[Self, args..]` for an obligation.
    App(String, Vec<Term>),
    /// A type that is not taken apart (`T::Out`, `dyn Fn(T)`): it may be any type, so it unifies
    /// with anything and binds nothing. It is equal only to itself, spelled the same.
    Opaque(String, Vec<Term>),
}

impl Term {
    fn each_var(&self, f: &mut dyn FnMut(usize)) {
        match self {
            Term::Var(v) => f(*v),
            Term::App(_, args) | Term::Opaque(_, args) => {
                for a in args {
                    a.each_var(f);
                }
            }
        }
    }

    fn map_vars(&self, f: &dyn Fn(usize) -> Term) -> Term {
        match self {
            Term::Var(v) => f(*v),
            Term::App(h, args) => {
                Term::App(h.clone(), args.iter().map(|a| a.map_vars(f)).collect())
            }
            Term::Opaque(h, args) => {
                Term::Opaque(h.clone(), args.iter().map(|a| a.map_vars(f)).collect())
            }
        }
    }
}

/// First-order unification with an occurs check, over `Term`'s variables.
#[derive(Default)]
struct Unifier {
    bound: Vec<Option<Term>>,
}

impl Unifier {
    /// Make variables `0..n` known.
    fn fresh(&mut self, n: usize) {
        if self.bound.len() < n {
            self.bound.resize(n, None);
        }
    }

    /// `t` with its bound variables followed, at the top only.
    fn walk(&self, t: &Term) -> Term {
        let mut t = t.clone();
        while let Term::Var(v) = t {
            match self.bound.get(v).and_then(Option::as_ref) {
                Some(next) => t = next.clone(),
                None => break,
            }
        }
        t
    }

    /// `t` with every bound variable replaced.
    fn resolve(&self, t: &Term) -> Term {
        match self.walk(t) {
            Term::Var(v) => Term::Var(v),
            Term::App(h, args) => Term::App(h, args.iter().map(|a| self.resolve(a)).collect()),
            Term::Opaque(h, args) => {
                Term::Opaque(h, args.iter().map(|a| self.resolve(a)).collect())
            }
        }
    }

    fn occurs(&self, v: usize, t: &Term) -> bool {
        match self.walk(t) {
            Term::Var(w) => v == w,
            Term::App(_, args) | Term::Opaque(_, args) => args.iter().any(|a| self.occurs(v, a)),
        }
    }

    fn unify(&mut self, a: &Term, b: &Term) -> bool {
        match (self.walk(a), self.walk(b)) {
            (Term::Var(x), Term::Var(y)) if x == y => true,
            (Term::Var(x), t) | (t, Term::Var(x)) => {
                if self.occurs(x, &t) {
                    return false;
                }
                self.fresh(x + 1);
                self.bound[x] = Some(t);
                true
            }
            (Term::Opaque(..), _) | (_, Term::Opaque(..)) => true,
            (Term::App(h1, a1), Term::App(h2, a2)) => {
                h1 == h2
                    && a1.len() == a2.len()
                    && a1.iter().zip(&a2).all(|(x, y)| self.unify(x, y))
            }
        }
    }
}

/// Reads types in the terms of one impl, whose type and const parameters `vars` numbers.
struct Reader<'a> {
    vars: &'a HashMap<String, usize>,
}

impl Reader<'_> {
    /// `ty: tr<targs>` as the term `tr: [ty, targs..]`.
    fn obligation(&self, tr: &Ident, ty: &Type, targs: &[GenericArgument]) -> Term {
        let mut args = vec![self.ty(ty)];
        args.extend(targs.iter().filter_map(|a| self.arg(a)));
        Term::App(format!("{}:", crate::helper::unraw(tr)), args)
    }

    fn ty(&self, ty: &Type) -> Term {
        match ty {
            Type::Paren(p) => self.ty(&p.elem),
            Type::Group(g) => self.ty(&g.elem),
            Type::Path(TypePath { qself: None, path }) => {
                if path.leading_colon.is_none() && path.segments.len() == 1 {
                    let seg = &path.segments[0];
                    if let (PathArguments::None, Some(&v)) =
                        (&seg.arguments, self.vars.get(&seg.ident.to_string()))
                    {
                        return Term::Var(v);
                    }
                }
                // `T::Out`: a projection through a parameter.
                if path.segments.len() > 1
                    && path.leading_colon.is_none()
                    && self.vars.contains_key(&path.segments[0].ident.to_string())
                {
                    return self.opaque(quote!(#ty));
                }
                let mut head = String::new();
                if path.leading_colon.is_some() {
                    head.push_str("::");
                }
                let mut args = Vec::new();
                for (i, seg) in path.segments.iter().enumerate() {
                    if i > 0 {
                        head.push_str("::");
                    }
                    head.push_str(&crate::helper::unraw(&seg.ident));
                    match &seg.arguments {
                        PathArguments::None => {}
                        PathArguments::AngleBracketed(ab) => {
                            let before = args.len();
                            args.extend(ab.args.iter().filter_map(|a| self.arg(a)));
                            head.push_str(&format!("<{}>", args.len() - before));
                        }
                        PathArguments::Parenthesized(p) => {
                            args.extend(p.inputs.iter().map(|t| self.ty(t)));
                            head.push_str(&format!("({})", p.inputs.len()));
                            if let ReturnType::Type(_, out) = &p.output {
                                args.push(self.ty(out));
                                head.push_str("->");
                            }
                        }
                    }
                }
                Term::App(head, args)
            }
            Type::Reference(r) => Term::App(
                if r.mutability.is_some() { "&mut" } else { "&" }.to_string(),
                vec![self.ty(&r.elem)],
            ),
            Type::Ptr(p) => Term::App(
                if p.mutability.is_some() {
                    "*mut"
                } else {
                    "*const"
                }
                .to_string(),
                vec![self.ty(&p.elem)],
            ),
            Type::Slice(s) => Term::App("[]".to_string(), vec![self.ty(&s.elem)]),
            Type::Array(a) => {
                Term::App("[;]".to_string(), vec![self.ty(&a.elem), self.expr(&a.len)])
            }
            Type::Tuple(t) => Term::App(
                format!("({})", t.elems.len()),
                t.elems.iter().map(|e| self.ty(e)).collect(),
            ),
            Type::Never(_) => Term::App("!".to_string(), Vec::new()),
            _ => self.opaque(quote!(#ty)),
        }
    }

    /// A type or const argument. A lifetime gives `None`; an associated-type constraint is opaque.
    fn arg(&self, a: &GenericArgument) -> Option<Term> {
        match a {
            GenericArgument::Lifetime(_) => None,
            GenericArgument::Type(t) => Some(self.ty(t)),
            GenericArgument::Const(e) => Some(self.expr(e)),
            other => Some(self.opaque(quote!(#other))),
        }
    }

    fn expr(&self, e: &Expr) -> Term {
        if let Expr::Path(ExprPath {
            qself: None, path, ..
        }) = e
        {
            if let Some(&v) = path.get_ident().and_then(|i| self.vars.get(&i.to_string())) {
                return Term::Var(v);
            }
        }
        // `{ N }` is `N`.
        if let Expr::Block(ExprBlock { block, .. }) = e {
            if let [Stmt::Expr(inner, None)] = block.stmts.as_slice() {
                return self.expr(inner);
            }
        }
        match self.opaque(quote!(#e)) {
            Term::Opaque(s, vars) if vars.is_empty() => Term::App(format!("const {s}"), Vec::new()),
            t => t,
        }
    }

    /// `tokens` not taken apart, with the parameters it names.
    fn opaque(&self, tokens: TokenStream) -> Term {
        fn names(tokens: TokenStream, vars: &HashMap<String, usize>, out: &mut Vec<Term>) {
            for tt in tokens {
                match tt {
                    proc_macro2::TokenTree::Ident(i) => {
                        if let Some(&v) = vars.get(&i.to_string()) {
                            out.push(Term::Var(v));
                        }
                    }
                    proc_macro2::TokenTree::Group(g) => names(g.stream(), vars, out),
                    _ => {}
                }
            }
        }
        let mut args = Vec::new();
        names(tokens.clone(), self.vars, &mut args);
        Term::Opaque(tokens.to_string(), args)
    }
}

// ---------------------------------------------------------------------------------------------
// Calls on `Self`.
// ---------------------------------------------------------------------------------------------

/// The names an impl's method bodies use, to tell whether they may call a trait's methods.
struct Body {
    idents: HashSet<String>,
    /// A macro whose expansion is not known.
    opaque: bool,
}

impl Body {
    fn of(im: &ItemImpl) -> Self {
        struct Macros(bool);
        impl<'ast> syn::visit::Visit<'ast> for Macros {
            fn visit_macro(&mut self, m: &'ast Macro) {
                self.0 |= !plain_macro(&m.path);
            }
        }
        let mut idents = HashSet::new();
        let mut macros = Macros(false);
        for item in &im.items {
            if let ImplItem::Fn(f) = item {
                idents.extend(idents_in(quote!(#{&f.block})));
                syn::visit::Visit::visit_block(&mut macros, &f.block);
            }
        }
        Body {
            idents,
            opaque: macros.0,
        }
    }

    /// Whether the body may call a method of `tr`.
    fn may_call(&self, tr: &Ident, table: &Table) -> bool {
        self.opaque
            || table.get(tr).map_or(true, |(t, _, _)| {
                trait_fns(t).any(|f| self.idents.contains(&f.sig.ident.to_string()))
            })
    }
}

/// Whether an impl's body may call its own trait's methods (or its ranked supertraits') on `Self`,
/// through the rank-lowered `Self` bound. Read from the call sites. A call is on `Self` when its
/// receiver is `self`, `*self`, `&self` or `&mut self`, a local bound to one of those
/// (`let s = &*self;`), a value of the impl's own type (`Self(..)`, `A(..)`, `Self::new()`), or its
/// qualified type or first argument is (`<Self as Tr>::f(..)`, `Tr::f(self, ..)`). Another member
/// or a closure's parameter is not: such a call goes down a bound. A call that cannot be placed (on
/// a field of `self`, which may be a `Box<Self>`; a trait's method called with no argument; a
/// method named as a value; one inside a macro whose expansion is not known) may be on `Self`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SelfCalls {
    /// No call may be.
    None,
    /// One call may be, and it is the body's only call of a cycle method: it either calls `Self`
    /// or goes down another bound, never both.
    OnlyOwn,
    /// Any other body: several calls, or a macro whose expansion is not known.
    Any,
}

/// Whether `path` names one of `PLAIN_MACROS`, bare or rooted at `std`, `core` or `alloc`
/// (`::std::format!`).
fn plain_macro(path: &Path) -> bool {
    let Some(last) = path.segments.last() else {
        return false;
    };
    if !PLAIN_MACROS.contains(&last.ident.to_string().as_str()) {
        return false;
    }
    match path.segments.len() {
        1 => path.leading_colon.is_none(),
        2 => ["std", "core", "alloc"].contains(&path.segments[0].ident.to_string().as_str()),
        _ => false,
    }
}

/// Whether `ident` is the impl's self type head `head`, as written or as `nesting` aliases it.
fn names_own_head(head: &Ident, ident: &Ident) -> bool {
    let (h, l) = (crate::helper::unraw(head), crate::helper::unraw(ident));
    h == l || h.starts_with(&format!("__DecycleNat_{l}_"))
}

/// Macros whose expansion calls no method their tokens do not name.
const PLAIN_MACROS: &[&str] = &[
    "assert",
    "assert_eq",
    "assert_ne",
    "cfg",
    "column",
    "concat",
    "dbg",
    "debug_assert",
    "debug_assert_eq",
    "debug_assert_ne",
    "env",
    "eprint",
    "eprintln",
    "file",
    "format",
    "format_args",
    "line",
    "matches",
    "module_path",
    "panic",
    "print",
    "println",
    "stringify",
    "todo",
    "unimplemented",
    "unreachable",
    "vec",
    "write",
    "writeln",
];

/// A call site that may be on `Self`, for the error.
struct SelfSite {
    at: TokenStream,
    /// Plainly on `Self`; else it cannot be placed.
    plain: bool,
}

impl SelfCalls {
    fn of(
        trait_: &ItemTrait,
        im: &ItemImpl,
        table: &Table,
        heads: &HashSet<Ident>,
    ) -> (Self, Vec<SelfSite>) {
        let methods = |t: &ItemTrait| {
            trait_fns(t)
                .map(|f| f.sig.ident.to_string())
                .collect::<Vec<_>>()
        };
        let all: HashSet<String> = table.values().flat_map(|(t, _, _)| methods(t)).collect();
        let mut own: HashSet<String> = methods(trait_).into_iter().collect();
        for (sup, _) in all_ranked_supers(trait_, &impl_trait_args(im), table) {
            if let Some((sup_trait, _, _)) = table.get(&sup) {
                own.extend(methods(sup_trait));
            }
        }
        let own_head = crate::names::local_type_head_ident(&im.self_ty);
        let others: HashSet<Ident> = heads
            .iter()
            .filter(|h| Some(*h) != own_head.as_ref())
            .cloned()
            .collect();
        let mut sites = Sites {
            all: &all,
            own: &own,
            others: &others,
            own_head: own_head.as_ref(),
            self_locals: HashSet::new(),
            total: 0,
            maybe_self: Vec::new(),
            unknown: false,
            in_call: false,
        };
        for item in &im.items {
            if let ImplItem::Fn(f) = item {
                sites.self_locals = self_locals(&f.block, &sites);
                syn::visit::Visit::visit_block(&mut sites, &f.block);
            }
        }
        let calls = if sites.unknown {
            SelfCalls::Any
        } else if sites.maybe_self.is_empty() {
            SelfCalls::None
        } else if sites.total >= 2 {
            SelfCalls::Any
        } else {
            SelfCalls::OnlyOwn
        };
        (calls, sites.maybe_self)
    }
}

/// The locals of `block` bound to `self` or a local bound so (`let s = &*self;`), by a `let` with
/// a plain name.
fn self_locals(block: &Block, sites: &Sites) -> HashSet<Ident> {
    struct Lets<'a>(Vec<(&'a Ident, &'a Expr)>);
    impl<'ast> syn::visit::Visit<'ast> for Lets<'ast> {
        fn visit_local(&mut self, l: &'ast Local) {
            let mut pat = &l.pat;
            if let Pat::Type(pt) = pat {
                pat = &pt.pat;
            }
            if let (Pat::Ident(pi), Some(init)) = (pat, &l.init) {
                if pi.subpat.is_none() {
                    self.0.push((&pi.ident, &init.expr));
                }
            }
            syn::visit::visit_local(self, l);
        }
        fn visit_item(&mut self, _: &'ast Item) {}
    }
    let mut lets = Lets(Vec::new());
    syn::visit::Visit::visit_block(&mut lets, block);
    let mut found: HashSet<Ident> = HashSet::new();
    loop {
        let before = found.len();
        for (ident, init) in &lets.0 {
            if sites.self_value(init, &found) {
                found.insert((*ident).clone());
            }
        }
        if found.len() == before {
            return found;
        }
    }
}

/// Counts an impl body's call sites of the cycle's methods.
struct Sites<'a> {
    /// The methods of every trait of the cycle.
    all: &'a HashSet<String>,
    /// The methods of the impl's trait and its ranked supertraits.
    own: &'a HashSet<String>,
    /// The heads of the cycle's other types.
    others: &'a HashSet<Ident>,
    own_head: Option<&'a Ident>,
    /// The locals of the method being read that are bound to `self` (`self_locals`).
    self_locals: HashSet<Ident>,
    total: usize,
    /// The sites that may call `Self`.
    maybe_self: Vec<SelfSite>,
    /// A macro whose expansion is not known.
    unknown: bool,
    /// The path being visited is the function of a call, which `visit_expr_call` reads.
    in_call: bool,
}

/// Where a call site goes, as far as the syntax tells.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Placed {
    OnSelf,
    Elsewhere,
    Unknown,
}

impl Sites<'_> {
    /// Whether `path` names the impl's own type: `Self`, or its head.
    fn own_type(&self, path: &Path) -> bool {
        path.is_ident("Self")
            || path
                .get_ident()
                .is_some_and(|i| self.own_head.is_some_and(|h| names_own_head(h, i)))
    }

    /// A value plainly of the impl's own type: `self` (also behind `*`, `&` and `&mut`), a local in
    /// `locals`, `Self` or the impl's own head as a value (`Self(..)`, `A { .. }`), or the result
    /// of an associated fn of it (`Self::new()`).
    fn self_value(&self, e: &Expr, locals: &HashSet<Ident>) -> bool {
        match e {
            Expr::Paren(p) => self.self_value(&p.expr, locals),
            Expr::Group(g) => self.self_value(&g.expr, locals),
            Expr::Reference(r) => self.self_value(&r.expr, locals),
            Expr::Unary(u) if matches!(u.op, UnOp::Deref(_)) => self.self_value(&u.expr, locals),
            Expr::Path(p) if p.qself.is_none() => {
                p.path.is_ident("self")
                    || p.path.get_ident().is_some_and(|i| locals.contains(i))
                    || self.own_type(&p.path)
            }
            Expr::Struct(st) => st.qself.is_none() && self.own_type(&st.path),
            Expr::Call(c) => match &*c.func {
                Expr::Path(p) if p.qself.is_none() => {
                    let segs = &p.path.segments;
                    self.own_type(&p.path)
                        || (segs.len() == 2
                            && p.path.leading_colon.is_none()
                            && self.own_type(&Path::from(segs[0].ident.clone())))
                }
                _ => false,
            },
            _ => false,
        }
    }

    /// Where a call with receiver `e` goes. A field of `self` may be a `Box<Self>`, which a method
    /// call reaches by auto-deref.
    fn receiver(&self, e: &Expr) -> Placed {
        if self.self_value(e, &self.self_locals) {
            Placed::OnSelf
        } else if self.self_field(e) {
            Placed::Unknown
        } else {
            Placed::Elsewhere
        }
    }

    /// A field of `self` (`self.0`, `self.a.b`), also behind `&`, `*` or parentheses.
    fn self_field(&self, e: &Expr) -> bool {
        match e {
            Expr::Paren(p) => self.self_field(&p.expr),
            Expr::Group(g) => self.self_field(&g.expr),
            Expr::Reference(r) => self.self_field(&r.expr),
            Expr::Unary(u) if matches!(u.op, UnOp::Deref(_)) => self.self_field(&u.expr),
            Expr::Field(f) => {
                self.self_value(&f.base, &self.self_locals) || self.self_field(&f.base)
            }
            _ => false,
        }
    }

    /// Where a call by the path `p` goes, with its first argument `first` (`None` when the path is
    /// named as a value, not called).
    fn by_path(&self, p: &ExprPath, first: Option<Option<&Expr>>) -> Placed {
        if let Some(q) = &p.qself {
            return if self.may_be_self(&q.ty) {
                Placed::OnSelf
            } else {
                Placed::Elsewhere
            };
        }
        let segs = &p.path.segments;
        if segs.len() == 2 && p.path.leading_colon.is_none() {
            let head = Path::from(segs[0].ident.clone());
            if self.own_type(&head) {
                return Placed::OnSelf;
            }
            if self.others.contains(&segs[0].ident) {
                return Placed::Elsewhere;
            }
        }
        // A trait's method: the first argument is the receiver.
        match first {
            Some(Some(a)) => self.receiver(a),
            _ => Placed::Unknown,
        }
    }

    fn count(&mut self, name: &str, placed: Placed, at: TokenStream) {
        if !self.all.contains(name) {
            return;
        }
        self.total += 1;
        if self.own.contains(name) && placed != Placed::Elsewhere {
            self.maybe_self.push(SelfSite {
                at,
                plain: placed == Placed::OnSelf,
            });
        }
    }

    /// `Self`, or a path whose last segment may name the impl's self type.
    fn may_be_self(&self, ty: &Type) -> bool {
        match crate::names::strip_parens(ty) {
            Type::Path(TypePath { qself: None, path }) => {
                let Some(last) = path.segments.last() else {
                    return true;
                };
                last.ident == "Self"
                    || self
                        .own_head
                        .is_some_and(|h| names_own_head(h, &last.ident))
            }
            Type::Path(_) | Type::Macro(_) | Type::Infer(_) | Type::Verbatim(_) => true,
            _ => false,
        }
    }

    /// The cycle's methods a macro's tokens name: each may be a call on `Self`.
    fn tokens(&mut self, m: &Macro) {
        fn names(tokens: TokenStream, out: &mut Vec<String>) {
            for tt in tokens {
                match tt {
                    proc_macro2::TokenTree::Ident(i) => out.push(i.to_string()),
                    proc_macro2::TokenTree::Group(g) => names(g.stream(), out),
                    _ => {}
                }
            }
        }
        let mut found = Vec::new();
        names(m.tokens.clone(), &mut found);
        for name in found {
            self.count(&name, Placed::Unknown, quote!(#m));
        }
    }
}

impl<'ast> syn::visit::Visit<'ast> for Sites<'_> {
    fn visit_expr_method_call(&mut self, m: &'ast ExprMethodCall) {
        let placed = self.receiver(&m.receiver);
        self.count(&m.method.to_string(), placed, quote!(#m));
        syn::visit::visit_expr_method_call(self, m);
    }

    fn visit_expr_call(&mut self, c: &'ast ExprCall) {
        if let Expr::Path(p) = &*c.func {
            if let Some(last) = p.path.segments.last() {
                if p.qself.is_some() || p.path.segments.len() > 1 {
                    let placed = self.by_path(p, Some(c.args.first()));
                    self.count(&last.ident.to_string(), placed, quote!(#c));
                }
            }
            self.in_call = true;
        }
        syn::visit::visit_expr_call(self, c);
    }

    fn visit_expr_path(&mut self, p: &'ast ExprPath) {
        if !std::mem::take(&mut self.in_call) {
            if let Some(last) = p.path.segments.last() {
                if p.qself.is_some() || p.path.segments.len() > 1 {
                    let placed = self.by_path(p, None);
                    self.count(&last.ident.to_string(), placed, quote!(#p));
                }
            }
        }
        syn::visit::visit_expr_path(self, p);
    }

    fn visit_macro(&mut self, m: &'ast Macro) {
        if !plain_macro(&m.path) {
            self.unknown = true;
            self.maybe_self.push(SelfSite {
                at: quote!(#m),
                plain: false,
            });
        }
        self.tokens(m);
    }

    // A nested item does not see the impl's bounds.
    fn visit_item(&mut self, _: &'ast Item) {}
}

// ---------------------------------------------------------------------------------------------
// The error.
// ---------------------------------------------------------------------------------------------

/// The error for `call` of `node`, through which a run past the floor finds no re-entry fn. `entry`
/// is where a descent that finds none enters, and `hint` a `recurse_level` from which none does.
fn report(
    node: &Node,
    call: &Call,
    entry: Option<&Node>,
    hint: Option<usize>,
    table: &Table,
    aliases: &Aliases,
) {
    let (tr, ty, targs) = &call.obligation;
    let wanted = {
        let targs = (!targs.is_empty()).then(|| quote!(<#(#targs),*>));
        aliases.shown(&quote!(#ty: #tr #targs))
    };
    let (span, lead, needs): (TokenStream, String, &str) = match &node.origins[call.origin] {
        Origin::Bound(cb) => {
            let same = quote!(#{&cb.target}).to_string() == quote!(#ty).to_string()
                && cb.trait_ident == *tr;
            if same {
                (
                    quote!(#{&cb.target}),
                    "a call here finds no re-entry fn and panics".to_string(),
                    "proving this bound",
                )
            } else {
                (
                    quote!(#{&cb.target}),
                    format!(
                        "a call through this bound finds no re-entry fn for `{wanted}` and panics"
                    ),
                    "proving it",
                )
            }
        }
        Origin::SelfCall => (
            // At the call site decycle reads as one on `Self`; a plain one first.
            node.self_sites
                .iter()
                .find(|s| s.plain)
                .or(node.self_sites.first())
                .map_or_else(|| quote!(#{&node.im.self_ty}), |s| s.at.clone()),
            format!("a call on `Self` here finds no re-entry fn for `{wanted}` and panics"),
            "proving it",
        ),
    };
    // A call that cannot be placed is read as one on `Self`. If it is not, its qualified path says
    // so.
    let unplaced = matches!(node.origins[call.origin], Origin::SelfCall)
        .then(|| node.self_sites.iter().filter(|s| !s.plain).count())
        .filter(|n| *n > 0)
        .map(|n| {
            let example = format!(
                "`<B as {}>::{}(..)`",
                aliases.shown(&quote!(#{&node.trait_.ident})),
                trait_fns(node.trait_)
                    .next()
                    .map_or_else(|| "f".to_string(), |f| f.sig.ident.to_string()),
            );
            if n == 1 {
                format!(
                    "decycle cannot tell which type this call goes to (it names no type, or it is inside a macro whose expansion decycle cannot see), so it reads it as a call on `Self`: if it calls another member, write its qualified path ({example})"
                )
            } else {
                format!(
                    "decycle cannot tell which type {n} calls of this impl's body go to (they name no type, or they are inside a macro whose expansion decycle cannot see), so it reads them as calls on `Self`: if they call another member, write their qualified paths ({example})"
                )
            }
        });
    let depth = "set `support_infinite_cycle = false` to stop at a fixed depth (`recurse_level`)";
    let entry_note = entry.map(|e| {
        let targs = impl_trait_args(e.im);
        let targs = (!targs.is_empty()).then(|| quote!(<#(#targs),*>));
        let tr = &e.trait_.ident;
        let ty = &e.im.self_ty;
        format!(
            "a run that enters the cycle at `{}` gets there with no frame registering it",
            aliases.shown(&quote!(#ty: #tr #targs))
        )
    });
    let hint_note = hint.map(|level| {
        format!("from `recurse_level = {level}` on, a frame that registers it comes first")
    });
    let mut reach = reachable_side_bounds(node.im, ty, tr, targs, table);
    if let (Reach::Stated, Origin::Bound(cb)) = (&reach, &node.origins[call.origin]) {
        // A chain through a wrapper: what a type further down needs. A part outside the cycle
        // (bridged, or a premise) has no floor.
        if let Some(further) = chain(node.im, cb, table, &cycle_self_heads(table), usize::MAX)
            .into_iter()
            .filter(|e| {
                !covering_headers(node, &e.trait_ident, &e.ty, &e.targs, table, aliases).is_empty()
            })
            .map(|e| reachable_side_bounds(node.im, &e.ty, &e.trait_ident, &e.targs, table))
            .find(|r| !matches!(r, Reach::Stated))
        {
            reach = further;
        }
    }
    match reach {
        Reach::Missing(missing) => {
            let missing = missing
                .iter()
                .map(|b| format!("`{}`", aliases.shown(b)))
                .collect::<Vec<_>>()
                .join(", ");
            emit_error!(
                span,
                "decycle: past the floor, {}: this impl does not state {}, which {} needs, so it cannot register the re-entry fn",
                lead, missing, needs;
                help = "add {} to this impl's `where` clause, or {}", missing, depth;
                note =? unplaced;
                note =? entry_note;
                note =? hint_note
            );
        }
        Reach::Unknown(Some(unmatched)) => {
            let (utr, uty, utargs) = *unmatched;
            let unmatched = {
                let utargs = (!utargs.is_empty()).then(|| quote!(<#(#utargs),*>));
                aliases.shown(&quote!(#uty: #utr #utargs))
            };
            // The registering impl's parameters the unmatched bound names: `V` in `B: Tr<V>`.
            let named = idents_in(quote!(#uty #(#utargs)*));
            let params: Vec<String> = node
                .im
                .generics
                .type_params()
                .filter(|p| named.contains(&p.ident.to_string()))
                .map(|p| format!("`{}`", p.ident))
                .collect();
            let every = if params.is_empty() {
                "for every value of this impl's parameters".to_string()
            } else {
                format!("for every {}", params.join(", "))
            };
            let covers = covering_headers(node, &utr, &uty, &utargs, table, aliases);
            let covers_note = (!covers.is_empty()).then(|| {
                format!(
                    "the impls that may match it cover only {}",
                    covers.join(", ")
                )
            });
            emit_error!(
                span,
                "decycle: past the floor, {}: this impl cannot register the re-entry fn, since no impl matches `{}` {}, and no frame above it is sure to register it first",
                lead, unmatched, every;
                help = "narrow the bound to what an impl covers, or {}", depth;
                note =? unplaced;
                note =? covers_note;
                note =? entry_note;
                note =? hint_note
            )
        }
        Reach::Unknown(None) => emit_error!(
            span,
            "decycle: past the floor, {}: decycle cannot tell whether this impl states what {} needs, so it does not register the re-entry fn",
            lead, needs;
            help = "{}", depth;
            note =? unplaced;
            note =? entry_note;
            note =? hint_note
        ),
        Reach::Stated => emit_error!(
            span,
            "decycle: past the floor, {}: this impl does not register the re-entry fn, and no frame above it is sure to register it first",
            lead;
            help = "{}", depth;
            note =? unplaced;
            note =? entry_note;
            note =? hint_note
        ),
    }
}

/// The error for a public entry at the wrapper of `node`'s call `wrapper`, whose run reaches the
/// floor of `floor` with no re-entry fn registered. Only wrapper frames run between them, and they
/// register nothing: the wrapper's final impl registers its own fn and those of the types one rank
/// down.
fn report_entry(node: &Node, wrapper: &Call, floor: &Call, hint: Option<usize>, aliases: &Aliases) {
    let shown = |(tr, ty, targs): &(Ident, Type, Vec<GenericArgument>)| {
        let targs = (!targs.is_empty()).then(|| quote!(<#(#targs),*>));
        aliases.shown(&quote!(#ty: #tr #targs))
    };
    let span = match &node.origins[wrapper.origin] {
        Origin::Bound(cb) => quote!(#{&cb.target}),
        Origin::SelfCall => quote!(#{&node.im.self_ty}),
    };
    let depth = "set `support_infinite_cycle = false` to stop at a fixed depth (`recurse_level`)";
    let help = match hint {
        Some(level) => format!(
            "set `recurse_level = {level}` or more, so that a frame of a cycle member comes first, or {depth}"
        ),
        None => depth.to_string(),
    };
    emit_error!(
        span,
        "decycle: past the floor, a run that enters the cycle at `{}` finds no re-entry fn for `{}` and panics: the frames of the wrappers in between register nothing, and the wrapper's own impl registers only its own fn and those of the types one rank down",
        shown(&wrapper.obligation), shown(&floor.obligation);
        help = "{}", help
    );
}

/// Every ident in `tokens`.
fn idents_in(tokens: TokenStream) -> HashSet<String> {
    let mut out = HashSet::new();
    for tt in tokens {
        match tt {
            proc_macro2::TokenTree::Ident(i) => {
                out.insert(i.to_string());
            }
            proc_macro2::TokenTree::Group(g) => out.extend(idents_in(g.stream())),
            _ => {}
        }
    }
    out
}

/// The headers of the impls of `tr` that `ty: tr<targs>`, in `node`'s terms, may be an instance
/// of, each as `Self: Tr<args>`.
fn covering_headers(
    node: &Node,
    tr: &Ident,
    ty: &Type,
    targs: &[GenericArgument],
    table: &Table,
    aliases: &Aliases,
) -> Vec<String> {
    let Some((_, _, impls)) = table.get(tr) else {
        return Vec::new();
    };
    let wanted = node.reader().obligation(tr, ty, targs);
    impls
        .iter()
        .filter_map(|cand| {
            let vars: HashMap<String, usize> = cand
                .generics
                .params
                .iter()
                .filter_map(|p| match p {
                    GenericParam::Type(t) => Some(t.ident.to_string()),
                    GenericParam::Const(c) => Some(c.ident.to_string()),
                    GenericParam::Lifetime(_) => None,
                })
                .enumerate()
                .map(|(i, n)| (n, i))
                .collect();
            let cargs = impl_trait_args(cand);
            let header = Reader { vars: &vars }.obligation(tr, &cand.self_ty, &cargs);
            let self_ty = &cand.self_ty;
            let cargs = (!cargs.is_empty()).then(|| quote!(<#(#cargs),*>));
            may_unify(&header, vars.len(), &wanted, node.nvars)
                .then(|| format!("`{}`", aliases.shown(&quote!(#self_ty: #tr #cargs))))
        })
        .collect()
}

/// The aliases a module's member types get (`__DecycleNat_<name>_<module>`), to read them back as
/// the names the user wrote in an error.
struct Aliases {
    /// `_<module>`, when it can be told.
    module: Option<String>,
}

const ALIAS_PREFIX: &str = "__DecycleNat_";

impl Aliases {
    /// From the member heads of one module, which all end in the same `_<module>`. It is their
    /// longest common ending from an underscore; with one member, everything from its first.
    fn of(heads: &HashSet<Ident>) -> Self {
        let mut rests = heads
            .iter()
            .filter_map(|h| h.to_string().strip_prefix(ALIAS_PREFIX).map(str::to_string));
        let Some(first) = rests.next() else {
            return Aliases { module: None };
        };
        let mut common = first.clone();
        for rest in rests {
            while !rest.ends_with(&common) {
                common.remove(0);
            }
        }
        if common == first {
            // One member: its name cannot hold the module's.
            common = first.chars().skip(1).collect();
        }
        let module = common.find('_').map(|at| common[at..].to_string());
        Aliases { module }
    }

    /// `tokens` as a user would write them (`for<'x> &'x B: core::fmt::Debug`): without the token
    /// spacing, and with each member alias read back as its name.
    fn shown(&self, tokens: &TokenStream) -> String {
        let mut out = String::new();
        self.render(tokens.clone(), &mut out, &mut Last::Start);
        out.trim_end().to_string()
    }

    fn render(&self, tokens: TokenStream, out: &mut String, last: &mut Last) {
        use proc_macro2::{Delimiter, Spacing, TokenTree};
        for tt in tokens {
            match tt {
                TokenTree::Ident(i) => {
                    if *last == Last::Word {
                        out.push(' ');
                    }
                    out.push_str(&self.name(&i.to_string()));
                    *last = Last::Word;
                }
                TokenTree::Literal(l) => {
                    if *last == Last::Word {
                        out.push(' ');
                    }
                    out.push_str(&l.to_string());
                    *last = Last::Word;
                }
                TokenTree::Group(g) => {
                    let (open, close) = match g.delimiter() {
                        Delimiter::Parenthesis => ("(", ")"),
                        Delimiter::Bracket => ("[", "]"),
                        Delimiter::Brace => ("{ ", " }"),
                        Delimiter::None => ("", ""),
                    };
                    out.push_str(open);
                    *last = if open.is_empty() { *last } else { Last::Open };
                    self.render(g.stream(), out, last);
                    out.push_str(close);
                    if !close.is_empty() {
                        *last = Last::Word;
                    }
                }
                TokenTree::Punct(p) => {
                    let c = p.as_char();
                    let joint = p.spacing() == Spacing::Joint;
                    match (c, *last) {
                        // The second `:` of `::`, or the `>` of `->`.
                        (':', Last::Colon) => {
                            out.push(':');
                            *last = Last::Open;
                        }
                        ('>', Last::Minus) => {
                            out.push_str("> ");
                            *last = Last::Spaced;
                        }
                        (':', _) if joint => {
                            out.push(':');
                            *last = Last::Colon;
                        }
                        ('-', _) if joint => {
                            if *last == Last::Word {
                                out.push(' ');
                            }
                            out.push('-');
                            *last = Last::Minus;
                        }
                        (':' | ',' | ';', _) => {
                            out.push(c);
                            out.push(' ');
                            *last = Last::Spaced;
                        }
                        ('+' | '=', _) => {
                            if *last == Last::Word {
                                out.push(' ');
                            }
                            out.push(c);
                            out.push(' ');
                            *last = Last::Spaced;
                        }
                        ('<', _) => {
                            out.push('<');
                            *last = Last::Open;
                        }
                        ('>', _) => {
                            out.push('>');
                            *last = Last::Word;
                        }
                        _ => {
                            if *last == Last::Word {
                                out.push(' ');
                            }
                            out.push(c);
                            *last = Last::Open;
                        }
                    }
                }
            }
        }
    }

    /// `ident`, or the name it aliases.
    fn name(&self, ident: &str) -> String {
        match (ident.strip_prefix(ALIAS_PREFIX), &self.module) {
            (Some(rest), Some(module)) => match rest.strip_suffix(module.as_str()) {
                Some(name) if !name.is_empty() => name.to_string(),
                _ => ident.to_string(),
            },
            _ => ident.to_string(),
        }
    }
}

/// What `Aliases::render` printed last, for the spacing of what follows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Last {
    Start,
    /// An ident, literal, closing delimiter or `>`: a word follows after a space.
    Word,
    /// An opening delimiter, `<`, `::`, `&` or `'`: what follows is tight.
    Open,
    /// `, `, `: `, ` + ` and the like, already followed by a space.
    Spaced,
    /// The first `:` of `::`.
    Colon,
    /// The `-` of `->`.
    Minus,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heads(names: &[&str]) -> HashSet<Ident> {
        names
            .iter()
            .map(|n| Ident::new(n, Span::call_site()))
            .collect()
    }

    #[test]
    fn an_alias_reads_back_as_its_name() {
        let aliases = Aliases::of(&heads(&["__DecycleNat_Expr_m_x", "__DecycleNat_Term_m_x"]));
        let shown =
            aliases.shown(&quote!(for<'x> &'x __DecycleNat_Term_m_x<T>: ::core::fmt::Debug));
        assert_eq!(shown, "for<'x> &'x Term<T>: ::core::fmt::Debug");
        let one = Aliases::of(&heads(&["__DecycleNat_Group_parse_mod"]));
        assert_eq!(
            one.shown(&quote!(Vec<__DecycleNat_Group_parse_mod>: Clone)),
            "Vec<Group>: Clone"
        );
        let none = Aliases::of(&heads(&["Group"]));
        assert_eq!(none.shown(&quote!(Group: Clone)), "Group: Clone");
    }
}
