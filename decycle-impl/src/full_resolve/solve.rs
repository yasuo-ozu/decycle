//! The obligation graph of an impl, and the rewrite of its `where` clause.
//!
//! For each impl of the module, the solver builds the graph of what the impl needs. The root is
//! the impl's own head (`Expr: Eval`). Its edges go to the bounds of the impl. A bound on a trait
//! of the module is followed through what implements it: an impl of the module, an impl that an
//! announced type carries, or a rule of the trait. The predicates of that impl or rule, with its
//! parameters replaced as the match gives them, are the bound's own edges. A type parameter of an
//! impl that is not `?Sized`, and a type metavariable of a rule without `$t: ?Sized`, has the
//! implicit premise `T: Sized`, which is one of these edges too. A bound that nothing matches is a
//! leaf. So is a bound on another trait, on an associated type, or under `for<..>`.
//!
//! The bounds on a cycle of this graph are what rustc cannot prove (`E0275`). Each of them, where
//! the impl writes it, is replaced by the bounds that the cycle depends on outside itself: the
//! leaves reached from it. The impls then have no cyclic bound, and each one still states every
//! leaf that its body can need. This is the rewrite of the `coinduction` crate.

use std::collections::{HashMap, HashSet, VecDeque};

use proc_macro2::{Delimiter, Ident, TokenStream, TokenTree};
use proc_macro_error::abort;
use safegraph::graph::Graph as _;
use safegraph::VecGraph;
use syn::ext::IdentExt;
use syn::punctuated::Punctuated;
use syn::visit_mut::VisitMut;
use syn::{
    BoundLifetimes, GenericArgument, GenericParam, Generics, ItemImpl, Path, PathArguments,
    PredicateLifetime, PredicateType, Token, TraitBound, TraitBoundModifier, Type, TypeParamBound,
    TypePath, WherePredicate,
};
use template_quote::{quote, ToTokens};

use super::rules::Rule;
use crate::names::strip_parens;
use crate::unify::{Apply, Matcher, Params, Reading};

/// The most obligations one impl may reach. A module that reaches more is reported, instead of
/// running out of memory.
const MAX_NODES: usize = 1000;

/// How many times a bound may come back on a grown type (`G<W<T>>` from `G<T>`) before it is
/// reported as growing without end.
const MAX_GROWTH: usize = 8;

/// A trait the module works on: a `#[decycle]` trait of the module, or one that a `#[decycle] use`
/// brings in.
pub(crate) struct WorkingTrait {
    /// The name the module writes it by.
    pub(crate) local: Ident,
    /// The name of its definition, by which the impls that announced types carry and the rules
    /// name it.
    pub(crate) original: Ident,
    /// Its rules, from `decycle::rules(..)`.
    pub(crate) rules: Vec<Rule>,
}

/// A struct, enum or union that a `#[decycle] use` brings in, with the impls that its announcement
/// carries (`decycle::impls(..)`).
pub(crate) struct AnnouncedType {
    /// The name the module writes it by.
    pub(crate) local: Ident,
    /// The impls of the type, as its module wrote them.
    pub(crate) impls: Vec<ItemImpl>,
}

/// One trait bound: `X: Tr`, also `for<'a> X: for<'b> Tr`.
#[derive(Clone)]
pub(crate) struct TraitPred {
    /// `for<..>` on the predicate.
    pub(crate) binder: Option<BoundLifetimes>,
    /// `for<..>` on the bound.
    pub(crate) bound_binder: Option<BoundLifetimes>,
    pub(crate) ty: Type,
    pub(crate) path: Path,
}

impl TraitPred {
    fn bound(&self) -> TypeParamBound {
        TypeParamBound::Trait(TraitBound {
            paren_token: None,
            modifier: TraitBoundModifier::None,
            lifetimes: self.bound_binder.clone(),
            path: self.path.clone(),
        })
    }

    pub(crate) fn to_predicate(&self) -> WherePredicate {
        WherePredicate::Type(PredicateType {
            lifetimes: self.binder.clone(),
            bounded_ty: self.ty.clone(),
            colon_token: Default::default(),
            bounds: std::iter::once(self.bound()).collect(),
        })
    }
}

/// The predicates of `generics`: the bounds written on its parameters, then its `where` clause.
pub(crate) fn generics_predicates(generics: &Generics) -> Vec<WherePredicate> {
    let mut out = Vec::new();
    for param in &generics.params {
        match param {
            GenericParam::Type(tp) if !tp.bounds.is_empty() => {
                out.push(WherePredicate::Type(PredicateType {
                    lifetimes: None,
                    bounded_ty: ident_type(&tp.ident),
                    colon_token: Default::default(),
                    bounds: tp.bounds.clone(),
                }))
            }
            GenericParam::Lifetime(lp) if !lp.bounds.is_empty() => {
                out.push(WherePredicate::Lifetime(PredicateLifetime {
                    lifetime: lp.lifetime.clone(),
                    colon_token: Default::default(),
                    bounds: lp.bounds.clone(),
                }))
            }
            _ => {}
        }
    }
    out.extend(crate::names::where_predicates(generics).cloned());
    out
}

/// The trait bounds of `preds`, and the lifetime bounds beside them (`T: 'a`, `'a: 'b`). A
/// `?Sized` bound takes no part.
pub(crate) fn split_predicates<'a>(
    preds: impl IntoIterator<Item = &'a WherePredicate>,
) -> (Vec<TraitPred>, Vec<WherePredicate>) {
    let mut traits = Vec::new();
    let mut sides = Vec::new();
    for pred in preds {
        match pred {
            WherePredicate::Type(pt) => {
                let mut lifetimes = Punctuated::<TypeParamBound, Token![+]>::new();
                for bound in &pt.bounds {
                    match bound {
                        TypeParamBound::Trait(tb)
                            if matches!(tb.modifier, TraitBoundModifier::None) =>
                        {
                            traits.push(TraitPred {
                                binder: pt.lifetimes.clone(),
                                bound_binder: tb.lifetimes.clone(),
                                ty: pt.bounded_ty.clone(),
                                path: tb.path.clone(),
                            })
                        }
                        TypeParamBound::Lifetime(_) => lifetimes.push(bound.clone()),
                        _ => {}
                    }
                }
                if !lifetimes.is_empty() {
                    sides.push(WherePredicate::Type(PredicateType {
                        lifetimes: pt.lifetimes.clone(),
                        bounded_ty: pt.bounded_ty.clone(),
                        colon_token: pt.colon_token,
                        bounds: lifetimes,
                    }));
                }
            }
            other => sides.push(other.clone()),
        }
    }
    (traits, sides)
}

/// The type `ident`.
fn ident_type(ident: &Ident) -> Type {
    Type::Path(TypePath {
        qself: None,
        path: crate::ident_to_path(ident),
    })
}

/// Whether `bound` is `?Sized`.
fn is_maybe_sized(bound: &TypeParamBound) -> bool {
    matches!(bound, TypeParamBound::Trait(TraitBound { modifier: TraitBoundModifier::Maybe(_), path, .. })
        if path.segments.last().is_some_and(|seg| seg.ident == "Sized"))
}

/// The names of the type parameters of `generics` that are bounded `?Sized`, inline or in the
/// `where` clause.
pub(crate) fn maybe_sized_params(generics: &Generics) -> HashSet<String> {
    let mut out = HashSet::new();
    for param in &generics.params {
        if let GenericParam::Type(tp) = param {
            if tp.bounds.iter().any(is_maybe_sized) {
                out.insert(tp.ident.to_string());
            }
        }
    }
    out.extend(maybe_sized_types(crate::names::where_predicates(generics)));
    out
}

/// The names of the bare types that `preds` bound `?Sized` (`T: ?Sized`).
pub(crate) fn maybe_sized_types<'a>(
    preds: impl IntoIterator<Item = &'a WherePredicate>,
) -> HashSet<String> {
    preds
        .into_iter()
        .filter_map(|pred| match pred {
            WherePredicate::Type(pt)
                if pt.lifetimes.is_none() && pt.bounds.iter().any(is_maybe_sized) =>
            {
                match strip_parens(&pt.bounded_ty) {
                    Type::Path(TypePath { qself: None, path }) => {
                        path.get_ident().map(|i| i.unraw().to_string())
                    }
                    _ => None,
                }
            }
            _ => None,
        })
        .collect()
}

/// `ty: ::core::marker::Sized`: the premise that a type parameter has unless it is `?Sized`.
pub(crate) fn sized_pred(ty: Type) -> TraitPred {
    TraitPred {
        binder: None,
        bound_binder: None,
        ty,
        path: syn::parse_quote!(::core::marker::Sized),
    }
}

/// The implicit `T: Sized` of each type parameter of `generics` that is not `?Sized`.
fn implicit_sized(generics: &Generics) -> Vec<TraitPred> {
    let maybe = maybe_sized_params(generics);
    generics
        .params
        .iter()
        .filter_map(|param| match param {
            GenericParam::Type(tp) if !maybe.contains(&tp.ident.to_string()) => {
                Some(sized_pred(ident_type(&tp.ident)))
            }
            _ => None,
        })
        .collect()
}

/// Whether `pred` is `X: Sized`, by the name of the trait.
fn is_sized_pred(pred: &TraitPred) -> bool {
    pred.binder.is_none()
        && pred.bound_binder.is_none()
        && pred
            .path
            .segments
            .last()
            .is_some_and(|seg| seg.ident == "Sized" && seg.arguments.is_none())
}

/// Whether `ty` is sized whatever its parameters are: a reference, a pointer, a fn pointer, an
/// array, `!`, a tuple whose last element is (the others must be), a primitive type other than
/// `str`, a pointer or container of the standard library (`Box`, `Vec`, `Option`, `Result`,
/// `String`, `PhantomData`, `Rc`, `Arc`, by the name of the last segment), one of
/// `sized_params` (the type parameters of the impl that are not `?Sized`), or a type of the module
/// named in `sized_types` (with any arguments).
pub(crate) fn known_sized(
    ty: &Type,
    sized_params: &HashSet<String>,
    sized_types: &HashSet<String>,
) -> bool {
    const PRIMITIVES: &[&str] = &[
        "bool", "char", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64",
        "i128", "isize", "f32", "f64",
    ];
    const STD: &[&str] = &[
        "Box",
        "Vec",
        "Option",
        "Result",
        "String",
        "PhantomData",
        "Rc",
        "Arc",
    ];
    match strip_parens(ty) {
        Type::Reference(_) | Type::Ptr(_) | Type::BareFn(_) | Type::Array(_) | Type::Never(_) => {
            true
        }
        Type::Tuple(tuple) => tuple
            .elems
            .last()
            .map_or(true, |last| known_sized(last, sized_params, sized_types)),
        Type::Path(TypePath { qself: None, path }) => {
            if let Some(ident) = path.get_ident() {
                let name = ident.unraw().to_string();
                if sized_params.contains(&name) || PRIMITIVES.contains(&name.as_str()) {
                    return true;
                }
            }
            if let Some(ident) = crate::names::bare_ident(path) {
                if sized_types.contains(&ident.unraw().to_string()) {
                    return true;
                }
            }
            path.segments
                .last()
                .is_some_and(|seg| STD.iter().any(|n| seg.ident == n))
        }
        _ => false,
    }
}

// ----- keys --------------------------------------------------------------------------------------

/// The text of `tokens`, to compare by: the spacing, the spans and the invisible groups that macro
/// expansion adds are not compared, and `r#Name` is `Name`. With `lenient`, `$crate` is `crate`.
pub(crate) fn key(tokens: &impl ToTokens, lenient: bool) -> String {
    fn walk(tokens: TokenStream, out: &mut String, lenient: bool) {
        for token in tokens {
            match token {
                TokenTree::Group(group) => {
                    let (open, close) = match group.delimiter() {
                        Delimiter::Parenthesis => ("(", ")"),
                        Delimiter::Brace => ("{", "}"),
                        Delimiter::Bracket => ("[", "]"),
                        Delimiter::None => {
                            walk(group.stream(), out, lenient);
                            continue;
                        }
                    };
                    out.push_str(open);
                    walk(group.stream(), out, lenient);
                    out.push_str(close);
                }
                TokenTree::Ident(ident) => {
                    let ident = ident.unraw().to_string();
                    out.push_str(if lenient && ident == "$crate" {
                        "crate"
                    } else {
                        &ident
                    });
                }
                TokenTree::Punct(punct) => out.push(punct.as_char()),
                TokenTree::Literal(literal) => out.push_str(&literal.to_string()),
            }
            out.push(' ');
        }
    }
    let mut out = String::new();
    walk(tokens.to_token_stream(), &mut out, lenient);
    out
}

/// The arguments of the last segment of `path`.
fn last_args(path: &Path) -> PathArguments {
    path.segments
        .last()
        .map_or(PathArguments::None, |seg| seg.arguments.clone())
}

// ----- the solver --------------------------------------------------------------------------------

/// An obligation of the graph: a trait bound, named as the module names it.
#[derive(Clone)]
struct Obligation {
    pred: TraitPred,
    /// The trait of the module that it names, if any.
    working: Option<usize>,
    /// What obligations are compared by.
    key: String,
    /// The part of `key` that names the trait.
    trait_key: String,
}

/// What can prove an obligation: an impl of the module, or one that an announced type carries.
struct Candidate {
    trait_ix: usize,
    self_ty: Type,
    trait_args: PathArguments,
    params: Params,
    preds: Vec<TraitPred>,
    sides: Vec<WherePredicate>,
    /// The module wrote it, so it names the traits as the module does.
    by_module: bool,
}

/// What proves an obligation: the obligations it needs, and the lifetime bounds beside them.
struct Proof {
    children: Vec<Obligation>,
    sides: Vec<WherePredicate>,
    /// No predicate was left out: a bound on an associated type that cannot be written, which rustc
    /// checks where the impl is used.
    complete: bool,
}

/// The traits, impls and announced types of a module, to solve its impls with.
pub(crate) struct Solver<'a> {
    traits: &'a [WorkingTrait],
    /// The types of the module that are sized whatever their arguments are.
    sized_types: &'a HashSet<String>,
    module: Vec<Candidate>,
    announced: Vec<Announced<'a>>,
}

/// An announced type, as the solver matches it.
struct Announced<'a> {
    /// The name the module writes it by.
    local: &'a Ident,
    /// The path its impls name it by, when it is not a bare name (`$crate::m::Data` from a module
    /// with `module = crate::m`), without arguments: the impls of other announced types name it so.
    path: Option<String>,
    impls: Vec<Candidate>,
}

/// The key of `path` without the arguments of its last segment.
fn path_key(path: &Path) -> String {
    let mut path = path.clone();
    if let Some(last) = path.segments.last_mut() {
        last.arguments = PathArguments::None;
    }
    key(&path, false)
}

/// The graph of one impl, as it is built.
#[derive(Default)]
struct Builder {
    nodes: Vec<Node>,
    index: HashMap<String, usize>,
    edges: Vec<(usize, usize)>,
    edge_set: HashSet<(usize, usize)>,
}

struct Node {
    ob: Obligation,
    /// The lifetime bounds of what proved it, which a rewritten impl keeps.
    sides: Vec<WherePredicate>,
    /// An impl or a rule matched it, and none of their predicates was left out.
    matched: bool,
    /// The node it was first reached from.
    parent: Option<usize>,
}

impl Builder {
    /// The node of `ob`, reached from `parent`, and whether it is new.
    fn insert(&mut self, ob: Obligation, parent: Option<usize>) -> (usize, bool) {
        if let Some(ix) = self.index.get(&ob.key) {
            return (*ix, false);
        }
        let ix = self.nodes.len();
        self.index.insert(ob.key.clone(), ix);
        self.nodes.push(Node {
            ob,
            sides: Vec::new(),
            matched: false,
            parent,
        });
        (ix, true)
    }

    fn edge(&mut self, from: usize, to: usize) {
        if self.edge_set.insert((from, to)) {
            self.edges.push((from, to));
        }
    }
}

impl<'a> Solver<'a> {
    pub(crate) fn new(
        traits: &'a [WorkingTrait],
        impls: &[ItemImpl],
        announced: &'a [AnnouncedType],
        sized_types: &'a HashSet<String>,
    ) -> Self {
        let mut solver = Solver {
            traits,
            sized_types,
            module: Vec::new(),
            announced: Vec::new(),
        };
        solver.module = impls
            .iter()
            .filter_map(|im| solver.candidate(im, true))
            .collect();
        solver.announced = announced
            .iter()
            .map(|ty| Announced {
                local: &ty.local,
                path: ty
                    .impls
                    .iter()
                    .find_map(|im| match strip_parens(&im.self_ty) {
                        Type::Path(TypePath { qself: None, path })
                            if crate::names::bare_ident(path).is_none() =>
                        {
                            Some(path_key(path))
                        }
                        _ => None,
                    }),
                impls: ty
                    .impls
                    .iter()
                    .filter_map(|im| solver.candidate(im, false))
                    .collect(),
            })
            .collect();
        solver
    }

    fn candidate(&self, im: &ItemImpl, by_module: bool) -> Option<Candidate> {
        let (negative, path, _) = im.trait_.as_ref()?;
        if negative.is_some() {
            return None;
        }
        let trait_ix = self.trait_of(path, by_module)?;
        let (mut preds, sides) = split_predicates(&generics_predicates(&im.generics));
        preds.extend(implicit_sized(&im.generics));
        Some(Candidate {
            trait_ix,
            self_ty: (*im.self_ty).clone(),
            trait_args: last_args(path),
            params: Params::of(im),
            preds,
            sides,
            by_module,
        })
    }

    /// The trait of the module that `path` names. The module names one by the name it writes, bare
    /// or as `self::Name`. The impls of announced types and the rules name it as its definition
    /// does: by a relative path (`Tr`, `crate::m::Tr`) ending in its own name.
    pub(crate) fn trait_of(&self, path: &Path, by_module: bool) -> Option<usize> {
        if by_module {
            let ident = crate::names::bare_ident(path)?;
            return self.traits.iter().position(|t| t.local == *ident);
        }
        let first = path.segments.first()?.ident.to_string();
        let relative = path.leading_colon.is_none()
            && (path.segments.len() == 1
                || ["crate", "$crate", "self", "super"].contains(&first.as_str()));
        if !relative {
            return None;
        }
        let last = &path.segments.last()?.ident;
        self.traits
            .iter()
            .position(|t| t.original == *last)
            .or_else(|| self.traits.iter().position(|t| t.local == *last))
    }

    /// The trait of the module that `path` names, written by the module (`own` is `None`), or by
    /// a rule or an impl of an announced type of the trait `own`: its own name is that trait, also
    /// when another trait of the module has the same name.
    fn trait_written(&self, path: &Path, own: Option<usize>) -> Option<usize> {
        let Some(own) = own else {
            return self.trait_of(path, true);
        };
        let found = self.trait_of(path, false)?;
        let last = &path.segments.last()?.ident;
        Some(if self.traits[own].original == *last {
            own
        } else {
            found
        })
    }

    /// `pred` as an obligation, its trait named as the module names it. `own` is as for
    /// [`trait_written`](Self::trait_written).
    fn obligation(&self, pred: &TraitPred, own: Option<usize>) -> Obligation {
        let working = self.trait_written(&pred.path, own);
        let mut pred = pred.clone();
        if let Some(ix) = working {
            let mut path = crate::ident_to_path(&self.traits[ix].local);
            path.segments[0].arguments = last_args(&pred.path);
            pred.path = path;
        }
        let trait_key = match working {
            Some(ix) => format!("#{} {}", ix, key(&last_args(&pred.path), false)),
            None => key(&pred.path, true),
        };
        let binders = format!(
            "{}{}",
            pred.binder
                .as_ref()
                .map_or(String::new(), |b| key(b, false)),
            pred.bound_binder
                .as_ref()
                .map_or(String::new(), |b| key(b, false))
        );
        let key = format!("{}|{}|{}", binders, key(&pred.ty, false), trait_key);
        Obligation {
            pred,
            working,
            key,
            trait_key,
        }
    }

    /// Whether `ob` is followed: a bound on a trait of the module, not under `for<..>`, without an
    /// associated-type constraint (`Tr<Out = X>`, which a rewrite could not keep), and not on an
    /// associated type.
    fn followed(&self, ob: &Obligation, receiver: &Params) -> bool {
        ob.working.is_some()
            && ob.pred.binder.is_none()
            && ob.pred.bound_binder.is_none()
            && !has_assoc_constraint(&ob.pred.path)
            && !is_projection(&ob.pred.ty, receiver)
    }

    /// The obligations that prove `ob`, and the lifetime bounds beside them: the predicates of the
    /// first impl of the module, rule of the trait, or impl of the announced type, in this order,
    /// that matches it. `None` when nothing does.
    fn expand(&self, ob: &Obligation, receiver: &Params) -> Option<Proof> {
        let ix = ob.working?;
        for c in self.module.iter().filter(|c| c.trait_ix == ix) {
            if let Some(found) = self.instantiate(c, &c.self_ty, ob, receiver) {
                return Some(found);
            }
        }
        for rule in &self.traits[ix].rules {
            let found = self.substitute(
                &rule.params,
                &rule.pattern,
                &rule.trait_args,
                &rule.preds,
                &rule.sides,
                Some(ix),
                ob,
                receiver,
            );
            if found.is_some() {
                return found;
            }
        }
        // An announced type, by the name the module writes it by, or by the path that the impls of
        // announced types name it by.
        let Type::Path(TypePath { qself: None, path }) = strip_parens(&ob.pred.ty) else {
            return None;
        };
        let local = crate::names::bare_ident(path);
        let written = path_key(path);
        let announced = self
            .announced
            .iter()
            .find(|a| local == Some(a.local) || a.path.as_ref() == Some(&written))?;
        for c in announced.impls.iter().filter(|c| c.trait_ix == ix) {
            // The impls name the type as their module does: name it as the bound does.
            let Some(pattern) = respell(&c.self_ty, path) else {
                continue;
            };
            if let Some(found) = self.instantiate(c, &pattern, ob, receiver) {
                return Some(found);
            }
        }
        None
    }

    fn instantiate(
        &self,
        c: &Candidate,
        self_ty: &Type,
        ob: &Obligation,
        receiver: &Params,
    ) -> Option<Proof> {
        self.substitute(
            &c.params,
            self_ty,
            &c.trait_args,
            &c.preds,
            &c.sides,
            (!c.by_module).then_some(c.trait_ix),
            ob,
            receiver,
        )
    }

    /// Match the head `self_ty: _<trait_args>` (variables `params`) against `ob`, and spell `preds`
    /// and `sides` with the match. `own` says who wrote them, as for
    /// [`trait_written`](Self::trait_written). `None` when the head does not match, or when a
    /// predicate names a variable that the match leaves open.
    #[allow(clippy::too_many_arguments)]
    fn substitute(
        &self,
        params: &Params,
        self_ty: &Type,
        trait_args: &PathArguments,
        preds: &[TraitPred],
        sides: &[WherePredicate],
        own: Option<usize>,
        ob: &Obligation,
        receiver: &Params,
    ) -> Option<Proof> {
        // `Self` is the type of the head, as the bound names it. Only an announced impl has it.
        let mut replace_self = super::ReplaceSelf(self_ty);
        let mut trait_args = trait_args.clone();
        replace_self.visit_path_arguments_mut(&mut trait_args);
        let mut matcher = Matcher::new(params, receiver, Reading::Premises);
        if !(matcher.ty(self_ty, &ob.pred.ty)
            && matcher.args(&trait_args, &last_args(&ob.pred.path)))
        {
            return None;
        }
        let subst = matcher.subst;
        let mut children = Vec::new();
        let mut complete = true;
        for original in preds {
            let mut pred = original.clone();
            replace_self.visit_type_mut(&mut pred.ty);
            replace_self.visit_path_mut(&mut pred.path);
            if mentions_self(&pred.ty) || mentions_self(&pred.path) {
                // `Self::E` is the impl's own: in another impl `Self` is another type, and
                // which trait `E` comes from is not known. Like a bound on `T::E` it is left to
                // rustc, which checks it where the impl is used.
                complete = false;
                continue;
            }
            let mut apply = Apply::new(&subst, params, receiver, Reading::Premises);
            apply.visit_type_mut(&mut pred.ty);
            apply.visit_path_mut(&mut pred.path);
            if apply.failed {
                // `T::E` with `T` a concrete type cannot be written (`Leaf::E` is ambiguous). Like
                // any bound on an associated type it is left to rustc, which checks it where the
                // impl is used.
                if is_projection(&original.ty, params) {
                    complete = false;
                    continue;
                }
                return None;
            }
            children.push(self.obligation(&pred, own));
        }
        let mut out_sides = Vec::new();
        for side in sides {
            let mut side = side.clone();
            replace_self.visit_where_predicate_mut(&mut side);
            let mut apply = Apply::new(&subst, params, receiver, Reading::Premises);
            apply.visit_where_predicate_mut(&mut side);
            if !apply.failed && !mentions_self(&side) {
                out_sides.push(side);
            }
        }
        Some(Proof {
            children,
            sides: out_sides,
            complete,
        })
    }

    /// Abort when node `ix` is a bound that comes back on a type that grows each time: when, on the
    /// way it was reached, the same trait was bounded on smaller types of its shape too often.
    fn check_growth(&self, graph: &Builder, ix: usize) {
        let ob = &graph.nodes[ix].ob;
        let mut grown = 0;
        let mut at = graph.nodes[ix].parent;
        while let Some(j) = at {
            let node = &graph.nodes[j];
            if node.ob.trait_key == ob.trait_key && grows(&node.ob.pred.ty, &ob.pred.ty) {
                grown += 1;
            }
            at = node.parent;
        }
        if grown >= MAX_GROWTH {
            abort!(
                ob.pred.ty,
                "decycle: `{}: {}` grows without end through the impls",
                display(&ob.pred.ty),
                display(&ob.pred.path);
                help = "a bound that comes back on a bigger type each time never closes a cycle; bound the type itself"
            );
        }
    }

    /// `im` with its `where` clause rewritten: each bound on a cycle of its graph is replaced by the
    /// bounds that the cycle depends on outside itself. `normalized` is `im` as the solver reads
    /// it, with the elided lifetimes of its header named. An impl of a trait that the module does not work on is returned as it is.
    pub(crate) fn rewrite(&self, im: &ItemImpl, normalized: &ItemImpl) -> ItemImpl {
        let Some((None, trait_path, _)) = &normalized.trait_ else {
            return im.clone();
        };
        if self.trait_of(trait_path, true).is_none() {
            return im.clone();
        }
        let normalizer = super::Normalizer::of(&super::name_elided(im));
        let receiver = Params::of(normalized);
        let mut graph = Builder::default();
        let root = self.obligation(
            &TraitPred {
                binder: None,
                bound_binder: None,
                ty: (*normalized.self_ty).clone(),
                path: trait_path.clone(),
            },
            None,
        );
        graph.insert(root, None);
        let mut queue = VecDeque::new();
        let (preds, _) = split_predicates(&generics_predicates(&normalized.generics));
        for pred in &preds {
            let (ix, new) = graph.insert(self.obligation(pred, None), Some(0));
            graph.edge(0, ix);
            if new {
                queue.push_back(ix);
            }
        }
        while let Some(ix) = queue.pop_front() {
            if graph.nodes.len() > MAX_NODES {
                abort!(
                    im.self_ty,
                    "decycle: the bounds of this impl reach more than {} obligations", MAX_NODES;
                    help = "a rule or an impl may grow the types without end"
                );
            }
            let ob = graph.nodes[ix].ob.clone();
            if !self.followed(&ob, &receiver) {
                continue;
            }
            self.check_growth(&graph, ix);
            if let Some(proof) = self.expand(&ob, &receiver) {
                graph.nodes[ix].sides = proof.sides;
                graph.nodes[ix].matched = proof.complete;
                for child in proof.children {
                    let (cix, new) = graph.insert(child, Some(ix));
                    graph.edge(ix, cix);
                    if new {
                        queue.push_back(cix);
                    }
                }
            }
        }

        // The cycles, and what each one depends on outside itself. An obligation that holds anyway
        // is left out: `X: Sized` for a type that is sized whatever the parameters are, and one
        // that an impl or a rule proves with only such obligations.
        let n = graph.nodes.len();
        let maybe_sized = maybe_sized_params(&normalized.generics);
        let sized_params: HashSet<String> = receiver
            .names
            .iter()
            .filter(|name| !receiver.consts.contains(*name) && !maybe_sized.contains(*name))
            .cloned()
            .collect();
        let mut children = vec![Vec::new(); n];
        for &(a, b) in &graph.edges {
            children[a].push(b);
        }
        let mut holds = vec![false; n];
        loop {
            let mut changed = false;
            for m in 0..n {
                let node = &graph.nodes[m];
                let now = !holds[m]
                    && if node.ob.working.is_none() && is_sized_pred(&node.ob.pred) {
                        known_sized(&node.ob.pred.ty, &sized_params, self.sized_types)
                    } else {
                        node.matched
                            && node.sides.is_empty()
                            && children[m].iter().all(|&c| holds[c])
                    };
                if now {
                    holds[m] = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let unconditional = |m: usize| holds[m];
        let mut composed = VecGraph::default();
        composed.scope_mut(|mut ctx| {
            let index: Vec<_> = (0..n)
                .map(|m| {
                    ctx.insert_node(m)
                        .expect("insertion into a VecGraph cannot fail")
                })
                .collect();
            for &(a, b) in &graph.edges {
                ctx.insert_edge((), [index[a], index[b]])
                    .expect("both endpoints are nodes");
            }
        });
        let components = crate::graph::cyclic_components(&composed);
        let mut component_of = vec![None; n];
        for (ci, members) in components.iter().enumerate() {
            for &m in members {
                component_of[m] = Some(ci);
            }
        }
        let deps: Vec<Vec<usize>> = (0..components.len())
            .map(|ci| {
                let mut seen = HashSet::new();
                graph
                    .edges
                    .iter()
                    .filter(|&&(a, b)| component_of[a] == Some(ci) && component_of[b] != Some(ci))
                    .filter(|&&(_, b)| !unconditional(b) && seen.insert(b))
                    .map(|&(_, b)| b)
                    .collect()
            })
            .collect();

        // The impl as written, with its bounds read as the solver reads them.
        let mut out = im.clone();
        let mut flattened = Vec::new();
        map_generics(&mut out.generics, |pred| {
            let mut pred = pred.clone();
            normalizer.ty(&mut pred.ty);
            normalizer.path(&mut pred.path);
            let ob = self.obligation(&pred, None);
            let ci = component_of[*graph.index.get(&ob.key)?]?;
            if !flattened.contains(&ci) {
                flattened.push(ci);
            }
            Some(
                deps[ci]
                    .iter()
                    .map(|&d| graph.nodes[d].ob.pred.clone())
                    .collect(),
            )
        });
        // The lifetime bounds that the bounds flattened away relied on.
        let sides: Vec<WherePredicate> = flattened
            .iter()
            .flat_map(|&ci| &components[ci])
            .flat_map(|&m| graph.nodes[m].sides.iter().cloned())
            .collect();
        if !sides.is_empty() {
            out.generics.make_where_clause().predicates.extend(sides);
        }
        dedup(&mut out.generics);
        // A bound that names an elided lifetime of the header needs it named. The impl is the same
        // (`impl<'a> Tr for &'a Foo` is `impl Tr for &Foo`), which clippy points out.
        if key(&out.generics.where_clause, false).contains(super::ELIDED) {
            out = super::name_elided(&out);
            out.attrs
                .push(syn::parse_quote!(#[allow(clippy::needless_lifetimes)]));
        }
        out
    }
}

/// `self_ty` (a path) named by `path`, with the arguments of its own last segment.
fn respell(self_ty: &Type, path: &Path) -> Option<Type> {
    let Type::Path(TypePath {
        qself: None,
        path: own,
    }) = strip_parens(self_ty)
    else {
        return None;
    };
    let mut path = path.clone();
    path.segments.last_mut()?.arguments = own.segments.last()?.arguments.clone();
    Some(Type::Path(TypePath { qself: None, path }))
}

/// Whether `tokens` name `Self` (as in `Self::E`, which is left once `Self` the type is replaced).
fn mentions_self(tokens: &impl ToTokens) -> bool {
    fn walk(tokens: TokenStream) -> bool {
        tokens.into_iter().any(|tt| match tt {
            TokenTree::Ident(ident) => ident == "Self",
            TokenTree::Group(group) => walk(group.stream()),
            _ => false,
        })
    }
    walk(tokens.to_token_stream())
}

/// Whether the trait of `path` has an associated-item constraint (`Tr<Out = X>`).
fn has_assoc_constraint(path: &Path) -> bool {
    matches!(&last_args(path), PathArguments::AngleBracketed(args)
        if args.args.iter().any(|arg| matches!(arg,
            GenericArgument::AssocType(_) | GenericArgument::AssocConst(_) | GenericArgument::Constraint(_))))
}

/// Whether `ty` is an associated type: `<T as Tr>::X`, or `T::X` on a parameter of the impl or on
/// `Self`. Nothing proves a bound on one but rustc.
fn is_projection(ty: &Type, receiver: &Params) -> bool {
    match strip_parens(ty) {
        Type::Path(TypePath { qself: Some(_), .. }) => true,
        Type::Path(TypePath { qself: None, path }) => {
            path.leading_colon.is_none()
                && path.segments.len() > 1
                && (path.segments[0].ident == "Self"
                    || receiver.names.contains(&path.segments[0].ident.to_string()))
        }
        _ => false,
    }
}

/// The constructor of `ty` and its type arguments: `Wrap < _ >` and `[T]` for `Wrap<T>`.
fn split_type(ty: &Type) -> (String, Vec<Type>) {
    let mut ty = strip_parens(ty).clone();
    let mut args = Vec::new();
    let mut take = |t: &mut Type| args.push(std::mem::replace(t, syn::parse_quote!(_)));
    match &mut ty {
        Type::Path(TypePath { qself: None, path }) => {
            for segment in &mut path.segments {
                if let PathArguments::AngleBracketed(arguments) = &mut segment.arguments {
                    for argument in &mut arguments.args {
                        if let GenericArgument::Type(t) = argument {
                            take(t);
                        }
                    }
                }
            }
        }
        Type::Tuple(tuple) => tuple.elems.iter_mut().for_each(&mut take),
        Type::Reference(syn::TypeReference { elem, .. })
        | Type::Array(syn::TypeArray { elem, .. })
        | Type::Slice(syn::TypeSlice { elem, .. })
        | Type::Ptr(syn::TypePtr { elem, .. }) => take(elem),
        _ => (),
    }
    (key(&ty, false), args)
}

/// Whether `big` is the type `small` grown: the same constructor, with each type argument of
/// `small` embedded in the one of `big`. `G<Wrap<T>>` grows from `G<T>`.
fn grows(small: &Type, big: &Type) -> bool {
    let ((small_head, small_args), (big_head, big_args)) = (split_type(small), split_type(big));
    small_head == big_head
        && small_args.len() == big_args.len()
        && small_args
            .iter()
            .zip(&big_args)
            .all(|(s, b)| embedded(s, b))
}

/// Whether `big` is `small`, possibly grown, with types around it: `T` in `Wrap<T>`.
fn embedded(small: &Type, big: &Type) -> bool {
    grows(small, big) || split_type(big).1.iter().any(|arg| embedded(small, arg))
}

/// `tokens` for a message: `a::B<C>`, not `a :: B < C >`.
pub(crate) fn display(tokens: &impl ToTokens) -> String {
    let s = format!(" {} ", tokens.to_token_stream());
    s.replace("$crate", "crate")
        .replace(" :: ", "::")
        .replace(":: ", "::")
        .replace(" < ", "<")
        .replace(" <", "<")
        .replace("< ", "<")
        .replace(" >", ">")
        .replace(" , ", ", ")
        .replace(" : ", ": ")
        .replace("& ", "&")
        .trim()
        .to_string()
}

/// Replace each trait bound of `generics` for which `f` gives a list by the bounds of that list.
/// A replacing bound on the bounded type stays where the bound was; one on another type goes to
/// the `where` clause.
fn map_generics(generics: &mut Generics, mut f: impl FnMut(&TraitPred) -> Option<Vec<TraitPred>>) {
    let mut extra = Vec::new();
    for param in generics.params.iter_mut() {
        if let GenericParam::Type(tp) = param {
            let bounded = ident_type(&tp.ident);
            extra.extend(map_bounds(&mut tp.bounds, &bounded, None, &mut f));
            if tp.bounds.is_empty() {
                tp.colon_token = None;
            }
        }
    }
    if let Some(wc) = &mut generics.where_clause {
        let mut preds = Punctuated::<WherePredicate, Token![,]>::new();
        for pred in std::mem::take(&mut wc.predicates) {
            match pred {
                WherePredicate::Type(mut pt) => {
                    let more = map_bounds(
                        &mut pt.bounds,
                        &pt.bounded_ty,
                        pt.lifetimes.as_ref(),
                        &mut f,
                    );
                    if !pt.bounds.is_empty() {
                        preds.push(WherePredicate::Type(pt));
                    }
                    preds.extend(more);
                }
                other => preds.push(other),
            }
        }
        wc.predicates = preds;
    }
    if !extra.is_empty() {
        generics.make_where_clause().predicates.extend(extra);
    }
}

fn map_bounds(
    bounds: &mut Punctuated<TypeParamBound, Token![+]>,
    bounded: &Type,
    binder: Option<&BoundLifetimes>,
    f: &mut impl FnMut(&TraitPred) -> Option<Vec<TraitPred>>,
) -> Vec<WherePredicate> {
    let mut extra = Vec::new();
    let mut kept = Punctuated::<TypeParamBound, Token![+]>::new();
    for bound in std::mem::take(bounds) {
        match bound {
            TypeParamBound::Trait(tb) if matches!(tb.modifier, TraitBoundModifier::None) => {
                let pred = TraitPred {
                    binder: binder.cloned(),
                    bound_binder: tb.lifetimes.clone(),
                    ty: bounded.clone(),
                    path: tb.path.clone(),
                };
                match f(&pred) {
                    None => kept.push(TypeParamBound::Trait(tb)),
                    Some(replacing) => {
                        for r in replacing {
                            if r.binder.is_none()
                                && binder.is_none()
                                && key(&r.ty, false) == key(bounded, false)
                            {
                                kept.push(r.bound());
                            } else {
                                extra.push(r.to_predicate());
                            }
                        }
                    }
                }
            }
            other => kept.push(other),
        }
    }
    *bounds = kept;
    extra
}

/// Drop the bounds of the `where` clause that `generics` states already, and an empty `where`.
fn dedup(generics: &mut Generics) {
    let mut seen = HashSet::new();
    for param in generics.params.iter() {
        if let GenericParam::Type(tp) = param {
            for bound in &tp.bounds {
                seen.insert(format!("|{}|{}", key(&tp.ident, false), key(bound, false)));
            }
        }
    }
    if let Some(wc) = &mut generics.where_clause {
        let mut preds = Punctuated::<WherePredicate, Token![,]>::new();
        for pred in std::mem::take(&mut wc.predicates) {
            match pred {
                WherePredicate::Type(mut pt) => {
                    let prefix = format!(
                        "{}|{}",
                        pt.lifetimes
                            .as_ref()
                            .map_or(String::new(), |b| key(b, false)),
                        key(&pt.bounded_ty, false)
                    );
                    pt.bounds = std::mem::take(&mut pt.bounds)
                        .into_iter()
                        .filter(|bound| seen.insert(format!("{}|{}", prefix, key(bound, false))))
                        .collect();
                    if !pt.bounds.is_empty() {
                        preds.push(WherePredicate::Type(pt));
                    }
                }
                other => {
                    if seen.insert(key(&other, false)) {
                        preds.push(other);
                    }
                }
            }
        }
        wc.predicates = preds;
        if wc.predicates.is_empty() {
            generics.where_clause = None;
        }
    }
}

/// The structs, enums and unions of `items` that are sized whatever their arguments are: an enum or
/// a union; a struct whose last field has a type that is sized, with the parameters of the struct
/// that are `?Sized` taken as unsized. A bound `X: Sized` on such a type holds, and is left out.
pub(crate) fn module_sized_types(items: &[syn::Item]) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut structs = Vec::new();
    for item in items {
        match item {
            syn::Item::Enum(e) => {
                out.insert(e.ident.unraw().to_string());
            }
            syn::Item::Union(u) => {
                out.insert(u.ident.unraw().to_string());
            }
            syn::Item::Struct(st) => structs.push(st),
            _ => {}
        }
    }
    // A struct may end in another struct of the module: repeat until nothing changes.
    loop {
        let mut changed = false;
        for st in &structs {
            let name = st.ident.unraw().to_string();
            if out.contains(&name) {
                continue;
            }
            let maybe = maybe_sized_params(&st.generics);
            let params: HashSet<String> = crate::names::type_param_idents(&st.generics)
                .iter()
                .map(|i| i.unraw().to_string())
                .filter(|name| !maybe.contains(name))
                .collect();
            let sized = st
                .fields
                .iter()
                .next_back()
                .map_or(true, |field| known_sized(&field.ty, &params, &out));
            if sized {
                out.insert(name);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    out
}

/// The impls `impls` of a module, rewritten: the bounds on the cycles that they form, with the
/// traits `traits` and the types `announced`, are replaced by what the cycles depend on.
/// `sized_types` names the types of the module that are sized whatever their arguments are
/// ([`module_sized_types`]).
pub(crate) fn solve(
    traits: &[WorkingTrait],
    announced: &[AnnouncedType],
    impls: &[ItemImpl],
    sized_types: &HashSet<String>,
) -> TokenStream {
    let normalized: Vec<ItemImpl> = impls
        .iter()
        .map(|im| super::normalized(&super::name_elided(im)))
        .collect();
    let solver = Solver::new(traits, &normalized, announced, sized_types);
    let rewritten = impls
        .iter()
        .zip(&normalized)
        .map(|(im, normalized)| solver.rewrite(im, normalized));
    quote! { #(#rewritten)* }
}
