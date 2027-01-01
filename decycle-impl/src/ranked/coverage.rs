//! Reject a cycle whose run past the floor would find no re-entry fn.
//!
//! A frame registers a re-entry fn only where the registration compiles: the registering impl must
//! state every side bound the registered impl reaches (`reachable_side_bounds`). Where it does
//! not, the registration is left out. That alone is harmless: another frame on the way down may
//! register the same impl. But the floor of `X`, entered from a frame of `Y` one rank above it,
//! finds only what frames registered before it. If some descent through the module's cyclic bounds
//! reaches that frame of `Y` with no frame on the way registering `X`, then that run panics when it
//! is the first on its thread to get there ("re-entry fn not registered"). This pass finds each
//! such bound and reports it at compile time instead, with what the registering impl is missing.
//!
//! The descent is read from the bounds the impls state, one rank per bound, from a public entry at
//! `recurse_level`. A call to a supertrait's method on `Self` stays at the frame's rank. A call no
//! stated bound shows (a call on `Self` that the rank-lowered `Self` bound carries, or through a
//! wrapper the module implements) is not followed. A bound that no descent of that length reaches
//! with the registration missing, or one whose target is an impl with a bare-param cyclic bound
//! (which registers itself on entry), is not reported.

use super::*;

/// One impl of the table, by trait and position.
type Node = usize;

/// Report every cyclic bound through which a run past the floor finds no re-entry fn. Only with
/// `support_infinite_cycle`: without it, the floor panics by design.
pub(super) fn check(
    in_order: &[&(ItemTrait, usize, Vec<ItemImpl>)],
    replacing_table: &Table,
    settled: &wrapper::Settled,
    recurse_level: usize,
) {
    let nodes: Vec<(&ItemTrait, &ItemImpl)> = in_order
        .iter()
        .flat_map(|(trait_, _, impls)| impls.iter().map(move |im| (trait_, im)))
        .collect();
    let index: HashMap<(String, usize), Node> = in_order
        .iter()
        .flat_map(|(trait_, _, impls)| (0..impls.len()).map(move |k| (trait_.ident.to_string(), k)))
        .enumerate()
        .map(|(n, key)| (key, n))
        .collect();
    // The impls of `tr` whose header matches `ty: tr<targs>`, as the registration check matches.
    let resolve = |tr: &Ident, ty: &Type, targs: &[GenericArgument]| -> Vec<Node> {
        let Some((_, _, impls)) = replacing_table.get(tr) else {
            return Vec::new();
        };
        impls
            .iter()
            .enumerate()
            .filter(|(_, cand)| {
                crate::unify::unify_obligation(
                    &crate::names::type_param_idents(&cand.generics),
                    &cand.self_ty,
                    &impl_trait_args(cand),
                    ty,
                    targs,
                )
                .is_some()
            })
            .filter_map(|(k, _)| index.get(&(tr.to_string(), k)).copied())
            .collect()
    };
    let heads = cycle_self_heads(replacing_table);

    // What each frame calls one rank down (`bounds`) and at its own rank (`supers`), and what it
    // registers.
    let mut bounds: Vec<Vec<(CyclicBound, Vec<Node>)>> = Vec::with_capacity(nodes.len());
    let mut supers: Vec<Vec<Node>> = Vec::with_capacity(nodes.len());
    let mut registers: Vec<HashSet<Node>> = Vec::with_capacity(nodes.len());
    for (n, (trait_, im)) in nodes.iter().enumerate() {
        let mut out = Vec::new();
        for cb in cyclic_where_bounds(im, replacing_table) {
            let headed =
                crate::helper::type_head_ident(&cb.target).is_some_and(|h| heads.contains(&h));
            if !headed && crate::names::names_bare(&cb.target, &heads) {
                continue; // a wrapper the module implements: its own plan registers the chain
            }
            let to = resolve(&cb.trait_ident, &cb.target, &cb.targs);
            out.push((cb, to));
        }
        let mut same_rank = Vec::new();
        let mut reg: HashSet<Node> = HashSet::new();
        for sup in supertrait_targets(trait_, im, replacing_table) {
            let to = resolve(&sup.trait_ident, &im.self_ty, &sup.targs);
            if sup.ok {
                reg.extend(to.iter().copied());
            }
            same_rank.extend(to);
        }
        if rule1_registration_ok(trait_, im, replacing_table) {
            reg.insert(n);
        }
        for cb in rule2_targets(im, replacing_table, settled) {
            reg.extend(resolve(&cb.trait_ident, &cb.target, &cb.targs));
        }
        bounds.push(out);
        supers.push(same_rank);
        registers.push(reg);
    }
    // Who calls each frame, one rank up and at its own rank.
    let mut callers: Vec<Vec<Node>> = vec![Vec::new(); nodes.len()];
    let mut same_rank_callers: Vec<Vec<Node>> = vec![Vec::new(); nodes.len()];
    for u in 0..nodes.len() {
        for v in bounds[u].iter().flat_map(|(_, to)| to) {
            callers[*v].push(u);
        }
        for v in &supers[u] {
            same_rank_callers[*v].push(u);
        }
    }
    // Whether some descent of `steps` bounds from a public entry reaches `y`, with no frame on the
    // way, `y`'s included, registering `x`. Walks back from `y` one rank at a time: each layer is
    // the frames that may stand at that rank.
    let reached_unregistered = |y: Node, x: Node, steps: usize| -> bool {
        let unregistered = |u: &Node| !registers[*u].contains(&x);
        let close = |mut layer: std::collections::BTreeSet<Node>| {
            let mut todo: Vec<Node> = layer.iter().copied().collect();
            while let Some(v) = todo.pop() {
                for &u in same_rank_callers[v].iter().filter(|u| unregistered(u)) {
                    if layer.insert(u) {
                        todo.push(u);
                    }
                }
            }
            layer
        };
        let mut layer = close([y].into_iter().collect());
        let mut seen: HashSet<Vec<Node>> = HashSet::new();
        for _ in 0..steps {
            if !seen.insert(layer.iter().copied().collect()) {
                return true; // the layers repeat, so they never run out
            }
            layer = close(
                layer
                    .iter()
                    .flat_map(|v| &callers[*v])
                    .copied()
                    .filter(unregistered)
                    .collect(),
            );
            if layer.is_empty() {
                return false;
            }
        }
        true
    };
    let aliases = Aliases::of(&heads);
    for (y, out) in bounds.iter().enumerate() {
        let (_, im) = nodes[y];
        for (cb, to) in out {
            let open = to.iter().any(|&x| {
                !registers[y].contains(&x)
                    && !impl_has_bare_param_cyclic_bound(nodes[x].1, replacing_table)
                    && reached_unregistered(y, x, recurse_level.saturating_sub(1))
            });
            if open {
                report(im, cb, replacing_table, &aliases);
            }
        }
    }
}

/// The error for the bound `cb` of `im`, through which a run past the floor finds no re-entry fn.
fn report(im: &ItemImpl, cb: &CyclicBound, replacing_table: &Table, aliases: &Aliases) {
    let reach = reachable_side_bounds(im, &cb.target, &cb.trait_ident, &cb.targs, replacing_table);
    let depth = "set `support_infinite_cycle = false` to stop at a fixed depth (`recurse_level`)";
    match reach {
        Reach::Stated => {}
        Reach::Missing(missing) => {
            let missing = missing
                .iter()
                .map(|b| format!("`{}`", aliases.shown(b)))
                .collect::<Vec<_>>()
                .join(", ");
            emit_error!(
                &cb.target,
                "decycle: past the floor, a call here finds no re-entry fn and panics: this impl does not state {}, which proving this bound needs, so it cannot register the re-entry fn",
                missing;
                help = "add {} to this impl's `where` clause, or {}", missing, depth
            );
        }
        Reach::Unknown => emit_error!(
            &cb.target,
            "decycle: past the floor, a call here finds no re-entry fn and panics: decycle cannot tell whether this impl states what proving this bound needs, so it does not register the re-entry fn";
            help = "{}", depth
        ),
    }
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
