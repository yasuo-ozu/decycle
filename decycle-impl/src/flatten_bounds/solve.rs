//! The obligation graph of an impl, and the rewrite of its `where` clause.
//!
//! For each impl of the module, the solver builds the graph of what the impl needs. The root is
//! the impl's own head (`Expr: Eval`). Its edges go to the bounds of the impl. A bound on a trait
//! of the module is followed through what implements it: an impl of the module, an impl that an
//! announced type carries, or a rule of the trait. The predicates of that impl or rule, with its
//! parameters replaced as the match gives them, are the bound's own edges. A type parameter of an
//! impl that is not `?Sized`, and a type metavariable of a rule without `$t: ?Sized`, has the
//! implicit premise `T: Sized`, which is one of these edges too. A bound that nothing matches is a
//! leaf. So is a bound on another trait, on an associated type, or under two `for<..>` (on the
//! predicate and on the bound, `E0316` in rustc).
//!
//! A bound under one `for<..>` (`for<'r> Sub<'r>: Tr`, or `Leaf: for<'r> Tr<&'r u8>`) is followed
//! like any other. The lifetimes it binds are fixed names: `for<'r> Sub<'r>` matches
//! `impl<'a> Tr for Sub<'a>`, but not `impl Tr for Sub<'static>`. A predicate of what matches it
//! that names one of them is under that `for<..>` too, with the lifetimes it names
//! (`for<'r> &'r u8: Clone`), and one without them is not (`List: Tr`). A predicate that has a
//! `for<..>` of its own besides, and a lifetime bound that names one of them, cannot be written so:
//! they are left to rustc.
//!
//! The bounds on a cycle of this graph are what rustc cannot prove (`E0275`). Each of them, where
//! the impl writes it, is replaced by the bounds that the cycle depends on outside itself: the
//! leaves reached from it. The impls then have no cyclic bound, and each one still states every
//! leaf that its body can need. This is the rewrite of the `coinduction` crate.
//!
//! The rewrite never drops what a cycle needs: that impl would hold where it does not, and a body
//! or a caller could pick another method. So a cycle through a proof that leaves a predicate out
//! ([`Gap`]) is an error: a predicate that cannot be written in the impl being rewritten, or the
//! associated-type constraint of a bound (`Tr<Out = u8>`, which is followed as its trait bound).
//! So is a bound that names an associated type of an obligation on the impl's own cycle: rustc
//! proves the obligation to read it, which needs the impl again.

use std::collections::{HashMap, HashSet, VecDeque};

use proc_macro2::{Delimiter, Ident, TokenStream, TokenTree};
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

use super::Failure;
use crate::analysis::{AnnouncedTrait, AnnouncedType, PathKey};
use crate::names::strip_parens;
use crate::unify::{Apply, Matcher, Params, Reading};

/// The most obligations one impl may reach. A module that reaches more is reported, instead of
/// running out of memory.
const MAX_NODES: usize = 1000;

/// How many times a bound may come back on a grown type (`G<W<T>>` from `G<T>`) before it is
/// reported as growing without end.
const MAX_GROWTH: usize = 8;

/// The trait of `traits` that `path` names, written by a rule or an impl of an announced type: the
/// one whose definition's name `path` ends in (`Tr`, `crate::m::Tr`, `::krate::Tr`), or else the
/// one the module names by that name.
pub(crate) fn trait_named(traits: &[AnnouncedTrait], path: &Path) -> Option<usize> {
    let last = &path.segments.last()?.ident;
    traits
        .iter()
        .position(|t| t.original == *last)
        .or_else(|| traits.iter().position(|t| t.local == *last))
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
pub(crate) fn ident_type(ident: &Ident) -> Type {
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
pub(crate) fn is_sized_pred(pred: &TraitPred) -> bool {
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
/// expansion adds are not compared, and `r#Name` is `Name`. `$crate` is not `crate`: read from
/// another crate, `$crate::X` and `crate::X` are two items.
pub(crate) fn key(tokens: &impl ToTokens) -> String {
    fn walk(tokens: TokenStream, out: &mut String) {
        for token in tokens {
            match token {
                TokenTree::Group(group) => {
                    let (open, close) = match group.delimiter() {
                        Delimiter::Parenthesis => ("(", ")"),
                        Delimiter::Brace => ("{", "}"),
                        Delimiter::Bracket => ("[", "]"),
                        Delimiter::None => {
                            walk(group.stream(), out);
                            continue;
                        }
                    };
                    out.push_str(open);
                    walk(group.stream(), out);
                    out.push_str(close);
                }
                TokenTree::Ident(ident) => out.push_str(&ident.unraw().to_string()),
                TokenTree::Punct(punct) => out.push(punct.as_char()),
                TokenTree::Literal(literal) => out.push_str(&literal.to_string()),
            }
            out.push(' ');
        }
    }
    let mut out = String::new();
    walk(tokens.to_token_stream(), &mut out);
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
pub(crate) struct Obligation {
    pub(crate) pred: TraitPred,
    /// The trait of the module that it names, if any.
    pub(crate) working: Option<usize>,
    /// What obligations are compared by.
    pub(crate) key: String,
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
#[derive(Default)]
pub(crate) struct Proof {
    pub(crate) children: Vec<Obligation>,
    pub(crate) sides: Vec<WherePredicate>,
    /// What the proof leaves out. Empty when nothing is.
    pub(crate) gaps: Vec<Gap>,
    /// The impls of the module that the obligation reaches, by their index, in the graph of
    /// `crate::analysis::analyze_announced`. The engine leaves it empty.
    pub(crate) reaches: Vec<usize>,
}

/// What the proof of an obligation leaves out, or does not know. A bound on a cycle through such
/// a proof cannot be replaced by what the cycle needs: the impl would hold where it does not, and
/// a program could compile and do something else. That is an error.
#[derive(Clone)]
pub(crate) enum Gap {
    /// A predicate of what proves the obligation that cannot be written in the impl being
    /// rewritten: as written there, what it is, and how to write it instead.
    Left {
        written: String,
        what: &'static str,
        help: &'static str,
    },
    /// The obligation's own associated-type constraint (`Tr<Out = u8>`), which a replaced bound
    /// loses.
    Constraint,
    /// The obligation reaches an impl of the module whose header it is not an instance of (it is
    /// more general), so what proves it is not known. Only the graph of
    /// `crate::analysis::analyze_announced` has it.
    Unmatched,
}

impl Gap {
    fn left(written: &impl ToTokens, what: &'static str, help: &'static str) -> Self {
        Gap::Left {
            written: display(written),
            what,
            help,
        }
    }

    /// The error at `at`, a bound of the impl being rewritten, whose cycle goes through
    /// `through`: the obligation whose proof has this gap.
    pub(crate) fn failure(&self, at: &impl ToTokens, through: &TraitPred) -> Failure {
        let through = display(&through.to_predicate());
        match self {
            Gap::Left {
                written,
                what,
                help,
            } => Failure::spanned(
                at,
                format!(
                    "decycle: this bound is on a cycle through `{through}`, and what proves that \
                     needs `{written}`, {what}: the bounds on the cycle cannot be replaced \
                     without it"
                ),
            )
            .help(*help),
            Gap::Constraint => Failure::spanned(
                at,
                format!(
                    "decycle: this bound is on a cycle through `{through}`, whose associated-type \
                     constraint would be lost when the bounds on the cycle are replaced"
                ),
            )
            .help(
                "write the bound without the constraint: once it is replaced, rustc reads the \
                 associated type from the impl that proves it",
            ),
            Gap::Unmatched => Failure::spanned(
                at,
                format!(
                    "decycle: this bound is on a cycle through `{through}`, which no impl of the \
                     module proves as written: what it needs is not known"
                ),
            )
            .help(
                "bound the types of the cycle so that each bound is an instance of the impl that \
                 proves it",
            ),
        }
    }
}

/// What a bound on `T::Out` is, when `T` is a concrete type where it is carried.
const PROJECTION: &str = "a bound on an associated type of a parameter, which cannot be written \
                          once the parameter is a concrete type";
const PROJECTION_HELP: &str = "name the trait of the associated type (`<T as Trait>::Out`): such \
                               a bound is carried as written, if the trait is not on the cycle";
const SELF_PROJECTION: &str = "a bound on an associated type of `Self`, which is another type in \
                               another impl";
const SELF_PROJECTION_HELP: &str = "name the type and the trait (`<Type as Trait>::Out`): such a \
                                    bound is carried as written, if the trait is not on the cycle";
const TWO_BINDERS: &str = "a bound under a `for<..>` of its own, which cannot go under the \
                           `for<..>` of the cycle's bound too";
const TWO_BINDERS_HELP: &str = "write the bound under one `for<..>`";
const BOUND_LIFETIME: &str = "a lifetime bound on a lifetime that the cycle's `for<..>` binds, \
                              which no `where` clause can state";
const BOUND_LIFETIME_HELP: &str =
    "write the cycle's bound without `for<..>`, or bound the types so that the impl needs no \
     bound on that lifetime";

/// The traits, impls and announced types of a module, to solve its impls with.
pub(crate) struct Solver<'a> {
    traits: &'a [AnnouncedTrait],
    /// The types of the module that are sized whatever their arguments are.
    pub(crate) sized_types: &'a HashSet<String>,
    module: Vec<Candidate>,
    /// In the graph of `crate::analysis::analyze_announced`, the impls of the module that have no
    /// node (their self type is not a path: `(A, B)`, `&T`). The engine has all in `module`.
    others: Vec<Candidate>,
    announced: Vec<AnnouncedMatch<'a>>,
    /// How the graph of `crate::analysis::analyze_announced` names the traits. `None` for the
    /// engine.
    listed: Option<Listed>,
}

/// How the graph of `crate::analysis::analyze_announced` names the traits: by the paths it lists,
/// as written. A trait that the module writes is one of them, and a rule or an impl of an announced
/// type that names a trait names it by the path listed for it.
pub(crate) struct Listed {
    /// The paths listed.
    pub(crate) paths: HashSet<PathKey>,
    /// For each trait, by its index, the path a rule or an announced impl is spelled with where it
    /// names the trait: a listed path that ends in its `local`. `None` when none is listed: the
    /// trait is not followed.
    pub(crate) spelled: Vec<Option<Path>>,
}

/// An announced type, as the solver matches it.
struct AnnouncedMatch<'a> {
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
    key(&path)
}

/// The graph of one impl, as it is built.
#[derive(Default)]
pub(crate) struct Builder {
    pub(crate) nodes: Vec<Node>,
    pub(crate) index: HashMap<String, usize>,
    pub(crate) edges: Vec<(usize, usize)>,
    edge_set: HashSet<(usize, usize)>,
}

pub(crate) struct Node {
    pub(crate) ob: Obligation,
    /// The lifetime bounds of what proved it, which a rewritten impl keeps.
    pub(crate) sides: Vec<WherePredicate>,
    /// An impl or a rule matched it, and none of their predicates was left out.
    matched: bool,
    /// What its proof leaves out ([`Proof::gaps`]).
    pub(crate) gaps: Vec<Gap>,
    /// Something matched it: it was followed, and proved.
    pub(crate) proved: bool,
    /// The impls of the module it reaches ([`Proof::reaches`]).
    pub(crate) reaches: Vec<usize>,
    /// The node it was first reached from.
    parent: Option<usize>,
}

impl Builder {
    /// The node of `ob`, reached from `parent`, and whether it is new.
    pub(crate) fn insert(&mut self, ob: Obligation, parent: Option<usize>) -> (usize, bool) {
        if let Some(ix) = self.index.get(&ob.key) {
            return (*ix, false);
        }
        let ix = self.nodes.len();
        self.index.insert(ob.key.clone(), ix);
        self.nodes.push(Node {
            ob,
            sides: Vec::new(),
            matched: false,
            gaps: Vec::new(),
            proved: false,
            reaches: Vec::new(),
            parent,
        });
        (ix, true)
    }

    pub(crate) fn edge(&mut self, from: usize, to: usize) {
        if self.edge_set.insert((from, to)) {
            self.edges.push((from, to));
        }
    }
}

impl<'a> Solver<'a> {
    pub(crate) fn new(
        traits: &'a [AnnouncedTrait],
        impls: &[ItemImpl],
        announced: &'a [AnnouncedType],
        sized_types: &'a HashSet<String>,
    ) -> Self {
        Self::with(traits, impls, announced, sized_types, None)
    }

    /// The solver of the graph of `crate::analysis::analyze_announced`: the traits named as
    /// `listed` says, `impls` the impls of its `in_module = true` nodes, in order, each one an
    /// impl of a listed trait, and `others` the other impls of the module, in order. Those of
    /// `others` that are not impls of a listed trait are left out.
    pub(crate) fn listed(
        traits: &'a [AnnouncedTrait],
        impls: &[ItemImpl],
        others: &[ItemImpl],
        announced: &'a [AnnouncedType],
        sized_types: &'a HashSet<String>,
        listed: Listed,
    ) -> Self {
        let mut solver = Self::with(traits, impls, announced, sized_types, Some(listed));
        assert_eq!(
            solver.module.len(),
            impls.len(),
            "each impl of a node is an impl of a listed trait"
        );
        solver.others = others
            .iter()
            .filter_map(|im| solver.candidate(im, true))
            .collect();
        solver
    }

    fn with(
        traits: &'a [AnnouncedTrait],
        impls: &[ItemImpl],
        announced: &'a [AnnouncedType],
        sized_types: &'a HashSet<String>,
        listed: Option<Listed>,
    ) -> Self {
        let mut solver = Solver {
            traits,
            sized_types,
            module: Vec::new(),
            others: Vec::new(),
            announced: Vec::new(),
            listed,
        };
        solver.module = impls
            .iter()
            .filter_map(|im| solver.candidate(im, true))
            .collect();
        solver.announced = announced
            .iter()
            .map(|ty| AnnouncedMatch {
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
    /// or as `self::Name`. The impls of announced types and the rules name it by any path that
    /// ends in the name of its definition (`Tr`, `crate::m::Tr`, `::krate::Tr`), or in the name
    /// the module writes. In the graph of `analyze_announced`, the module names a trait by a listed
    /// path, as written, that ends in the name it writes, and only a listed trait is one.
    pub(crate) fn trait_of(&self, path: &Path, by_module: bool) -> Option<usize> {
        if let Some(listed) = &self.listed {
            let ix = if by_module {
                if !listed.paths.contains(PathKey::from_ref(path)) {
                    return None;
                }
                let last = &path.segments.last()?.ident;
                self.traits.iter().position(|t| t.local == *last)?
            } else {
                trait_named(self.traits, path)?
            };
            return listed.spelled[ix].is_some().then_some(ix);
        }
        if by_module {
            let ident = crate::names::bare_ident(path)?;
            return self.traits.iter().position(|t| t.local == *ident);
        }
        trait_named(self.traits, path)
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
    /// [`trait_written`](Self::trait_written). In the graph of `analyze_announced`, a trait the
    /// module writes stays as written, and a rule or an announced impl names it by its listed path.
    /// A `for<..>` written on the bound alone is taken as the predicate's:
    /// `Leaf: for<'r> Tr<&'r u8>` is `for<'r> Leaf: Tr<&'r u8>`, one obligation.
    pub(crate) fn obligation(&self, pred: &TraitPred, own: Option<usize>) -> Obligation {
        let working = self.trait_written(&pred.path, own);
        let mut pred = pred.clone();
        if pred.binder.is_none() {
            pred.binder = pred.bound_binder.take();
        }
        if let (Some(ix), Some(listed)) = (working, &self.listed) {
            if own.is_some() {
                let mut path = listed.spelled[ix].clone().expect("a listed trait");
                if let Some(last) = path.segments.last_mut() {
                    last.arguments = last_args(&pred.path);
                }
                pred.path = path;
            }
        } else if let Some(ix) = working {
            let mut path = crate::ident_to_path(&self.traits[ix].local);
            path.segments[0].arguments = last_args(&pred.path);
            pred.path = path;
        }
        let trait_key = match working {
            Some(_) if self.listed.is_some() => key(&pred.path),
            Some(ix) => format!("#{} {}", ix, key(&last_args(&pred.path))),
            None => key(&pred.path),
        };
        let binders = format!(
            "{}{}",
            pred.binder.as_ref().map_or(String::new(), key),
            pred.bound_binder.as_ref().map_or(String::new(), key)
        );
        let key = format!("{}|{}|{}", binders, key(&pred.ty), trait_key);
        Obligation {
            pred,
            working,
            key,
            trait_key,
        }
    }

    /// Whether `ob` is followed: a bound on a trait of the module, under one `for<..>` at most,
    /// and not on an associated type. One with an associated-type constraint (`Tr<Out = X>`) is
    /// followed as its trait bound, so that a cycle through it is found. A rewrite could not keep
    /// the constraint, so its proof has a [`Gap::Constraint`].
    pub(crate) fn followed(&self, ob: &Obligation, receiver: &Params) -> bool {
        ob.working.is_some()
            && ob.pred.bound_binder.is_none()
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
        self.expand_outside(ob, receiver)
    }

    /// What proves `ob` through the impl of the module at `ix` (its index among the impls the
    /// solver was made with): its predicates, with its parameters as the match gives them. `None`
    /// when it does not match `ob`, or a predicate names a parameter that the match leaves open.
    pub(crate) fn expand_through(
        &self,
        ix: usize,
        ob: &Obligation,
        receiver: &Params,
    ) -> Option<Proof> {
        let c = &self.module[ix];
        self.instantiate(c, &c.self_ty, ob, receiver)
    }

    /// What proves `ob` through the first impl of the module that has no node and matches it
    /// ([`Solver::listed`]).
    pub(crate) fn expand_others(&self, ob: &Obligation, receiver: &Params) -> Option<Proof> {
        let ix = ob.working?;
        self.others
            .iter()
            .filter(|c| c.trait_ix == ix)
            .find_map(|c| self.instantiate(c, &c.self_ty, ob, receiver))
    }

    /// What proves `ob` through the impl `im`, whatever trait it implements: its predicates, with
    /// its parameters as the match of its header gives them, and a [`Gap::Constraint`] if `ob` has
    /// an associated-type constraint. `None` when the header does not match `ob` one way.
    pub(crate) fn fill_in(
        &self,
        im: &ItemImpl,
        ob: &Obligation,
        receiver: &Params,
    ) -> Option<Proof> {
        let (None, path, _) = im.trait_.as_ref()? else {
            return None;
        };
        let (mut preds, sides) = split_predicates(&generics_predicates(&im.generics));
        preds.extend(implicit_sized(&im.generics));
        let mut proof = self.substitute(
            &Params::of(im),
            &im.self_ty,
            &last_args(path),
            &preds,
            &sides,
            None,
            ob,
            receiver,
        )?;
        if has_assoc_constraint(&ob.pred.path) {
            proof.gaps.push(Gap::Constraint);
        }
        Some(proof)
    }

    /// What proves `ob` outside the module: the predicates of the first rule of the trait, or
    /// else impl of the announced type, that matches it.
    pub(crate) fn expand_outside(&self, ob: &Obligation, receiver: &Params) -> Option<Proof> {
        let ix = ob.working?;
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
        // The lifetimes that the `for<..>` of `ob` binds: fixed names, which the match may have put
        // in the predicates.
        let bound_names = binder_names(ob.pred.binder.as_ref());
        // An impl with no parameters states each of its predicates as a fact of its own, with no
        // parameters, which rustc checks there (such a bound must hold). So one that cannot be
        // written elsewhere may be left out: it holds, or that impl is an error.
        let generic = !params.names.is_empty() || !params.lifetimes.is_empty();
        let mut children = Vec::new();
        let mut gaps = Vec::new();
        for original in preds {
            let mut pred = original.clone();
            replace_self.visit_type_mut(&mut pred.ty);
            replace_self.visit_path_mut(&mut pred.path);
            if mentions_self(&pred.ty) || mentions_self(&pred.path) {
                // `Self::E` is the impl's own: in another impl `Self` is another type, and which
                // trait `E` comes from is not known.
                if generic {
                    gaps.push(Gap::left(
                        &original.to_predicate(),
                        SELF_PROJECTION,
                        SELF_PROJECTION_HELP,
                    ));
                }
                continue;
            }
            let mut apply = Apply::new(&subst, params, receiver, Reading::Premises);
            apply.visit_type_mut(&mut pred.ty);
            apply.visit_path_mut(&mut pred.path);
            if apply.failed {
                // `T::E` with `T` a concrete type cannot be written (`Leaf::E` is ambiguous).
                if is_projection(&original.ty, params) {
                    gaps.push(Gap::left(
                        &original.to_predicate(),
                        PROJECTION,
                        PROJECTION_HELP,
                    ));
                    continue;
                }
                return None;
            }
            // A `for<..>` of the predicate's own must not bind a name that the receiver or `ob`'s
            // `for<..>` has: it would shadow it.
            let taken: HashSet<String> = receiver
                .lifetimes
                .iter()
                .chain(&bound_names)
                .cloned()
                .collect();
            rename_apart(&mut pred, &taken);
            if pred.binder.is_none() {
                pred.binder = pred.bound_binder.take();
            }
            let names = lifetime_names(&pred.to_predicate());
            let named: Vec<&str> = bound_names
                .iter()
                .filter(|name| names.contains(*name))
                .map(String::as_str)
                .collect();
            if let (false, Some(binder)) = (named.is_empty(), &ob.pred.binder) {
                if pred.bound_binder.is_some() {
                    // Under a `for<..>` of its own, on the predicate and on the bound.
                    gaps.push(Gap::left(
                        &original.to_predicate(),
                        TWO_BINDERS,
                        TWO_BINDERS_HELP,
                    ));
                    continue;
                }
                // Under `ob`'s `for<..>`, with its own lifetimes after those.
                let mut under = binder_of(binder, &named);
                if let Some(own) = pred.binder.take() {
                    under.lifetimes.extend(own.lifetimes);
                }
                pred.binder = Some(under);
            }
            children.push(self.obligation(&pred, own));
        }
        let mut out_sides = Vec::new();
        for original in sides {
            let mut side = original.clone();
            replace_self.visit_where_predicate_mut(&mut side);
            let mut apply = Apply::new(&subst, params, receiver, Reading::Premises);
            apply.visit_where_predicate_mut(&mut side);
            if apply.failed || mentions_self(&side) {
                continue;
            }
            // A lifetime bound has no `for<..>` to put a name of `ob`'s under.
            let names = lifetime_names(&side);
            if bound_names.iter().any(|n| names.contains(n)) {
                gaps.push(Gap::left(original, BOUND_LIFETIME, BOUND_LIFETIME_HELP));
                continue;
            }
            out_sides.push(side);
        }
        Some(Proof {
            children,
            sides: out_sides,
            gaps,
            reaches: Vec::new(),
        })
    }

    /// Follow the nodes of `queue` in `graph`, and the nodes they lead to, through `expand`. An
    /// error when a bound grows without end ([`check_growth`](Self::check_growth)), or when the
    /// graph holds more than [`MAX_NODES`] obligations, at `at`, the self type of the impl.
    pub(crate) fn explore(
        &self,
        graph: &mut Builder,
        mut queue: VecDeque<usize>,
        receiver: &Params,
        at: &Type,
        mut expand: impl FnMut(&Obligation) -> Option<Proof>,
    ) -> Result<(), Failure> {
        while let Some(ix) = queue.pop_front() {
            if graph.nodes.len() > MAX_NODES {
                return Err(Failure::spanned(
                    at,
                    format!(
                        "decycle: the bounds of this impl reach more than {} obligations",
                        MAX_NODES
                    ),
                )
                .help("a rule or an impl may grow the types without end"));
            }
            let ob = graph.nodes[ix].ob.clone();
            if !self.followed(&ob, receiver) {
                continue;
            }
            self.check_growth(graph, ix)?;
            if let Some(mut proof) = expand(&ob) {
                if has_assoc_constraint(&ob.pred.path) {
                    proof.gaps.push(Gap::Constraint);
                }
                let node = &mut graph.nodes[ix];
                node.sides = proof.sides;
                node.matched = proof.gaps.is_empty();
                node.gaps = proof.gaps;
                node.proved = true;
                node.reaches = proof.reaches;
                for child in proof.children {
                    let (cix, new) = graph.insert(child, Some(ix));
                    graph.edge(ix, cix);
                    if new {
                        queue.push_back(cix);
                    }
                }
            }
        }
        Ok(())
    }

    /// An error when node `ix` is a bound that comes back on a type that grows each time: when, on
    /// the way it was reached, the same trait was bounded on smaller types of its shape too often.
    fn check_growth(&self, graph: &Builder, ix: usize) -> Result<(), Failure> {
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
            return Err(Failure::spanned(
                &ob.pred.ty,
                format!(
                    "decycle: `{}: {}` grows without end through the impls",
                    display(&ob.pred.ty),
                    display(&ob.pred.path)
                ),
            )
            .help("a bound that comes back on a bigger type each time never closes a cycle; bound the type itself"));
        }
        Ok(())
    }

    /// `im` with its `where` clause rewritten: each bound on a cycle of its graph is replaced by the
    /// bounds that the cycle depends on outside itself. `normalized` is `im` as the solver reads
    /// it, with the elided lifetimes of its header named. An impl of a trait that the module does
    /// not work on is returned as it is.
    pub(crate) fn rewrite(
        &self,
        im: &ItemImpl,
        normalized: &ItemImpl,
    ) -> Result<ItemImpl, Failure> {
        let Some((None, trait_path, _)) = &normalized.trait_ else {
            return Ok(im.clone());
        };
        if self.trait_of(trait_path, true).is_none() {
            return Ok(im.clone());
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
        self.explore(&mut graph, queue, &receiver, &im.self_ty, |ob| {
            self.expand(ob, &receiver)
        })?;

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
        let mut failure = None;
        map_generics(&mut out.generics, |written| {
            let mut pred = written.clone();
            normalizer.ty(&mut pred.ty);
            normalizer.path(&mut pred.path);
            let ob = self.obligation(&pred, None);
            let ci = component_of[*graph.index.get(&ob.key)?]?;
            // A proof on the cycle that leaves something out: replacing the bound would drop it.
            let gap = components[ci]
                .iter()
                .find_map(|&m| graph.nodes[m].gaps.first().map(|gap| (m, gap)));
            if let Some((m, gap)) = gap {
                failure.get_or_insert_with(|| {
                    gap.failure(&written.to_predicate(), &graph.nodes[m].ob.pred)
                });
                return None;
            }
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
        if let Some(failure) = failure {
            return Err(failure);
        }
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
        drop_instances(&mut out.generics, &im.self_ty);
        // A bound on an associated type of an obligation on the impl's own cycle: rustc proves the
        // obligation to read the type, which needs this impl again.
        if let Some(root_ci) = component_of[0] {
            let on_cycle = |projected: &TraitPred| {
                let mut projected = projected.clone();
                normalizer.ty(&mut projected.ty);
                normalizer.path(&mut projected.path);
                let ob = self.obligation(&projected, None);
                graph
                    .index
                    .get(&ob.key)
                    .is_some_and(|&m| component_of[m] == Some(root_ci))
            };
            check_projections(&out.generics, on_cycle)?;
        }
        // A bound that names an elided lifetime of the header needs it named. The impl is the same
        // (`impl<'a> Tr for &'a Foo` is `impl Tr for &Foo`), which clippy points out.
        if key(&out.generics.where_clause).contains(super::ELIDED) {
            out = super::name_elided(&out);
            out.attrs
                .push(syn::parse_quote!(#[allow(clippy::needless_lifetimes)]));
        }
        Ok(out)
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

/// The names of the lifetimes that `binder` binds (`'r`).
fn binder_names(binder: Option<&BoundLifetimes>) -> Vec<String> {
    binder
        .into_iter()
        .flat_map(|b| &b.lifetimes)
        .filter_map(|param| match param {
            GenericParam::Lifetime(l) => Some(l.lifetime.to_string()),
            _ => None,
        })
        .collect()
}

/// `binder` with only the lifetimes named `names`.
fn binder_of(binder: &BoundLifetimes, names: &[&str]) -> BoundLifetimes {
    let mut binder = binder.clone();
    binder.lifetimes = std::mem::take(&mut binder.lifetimes)
        .into_iter()
        .filter(|param| {
            matches!(param, GenericParam::Lifetime(l) if names.contains(&l.lifetime.to_string().as_str()))
        })
        .collect();
    binder
}

/// `pred` with each lifetime that a `for<..>` of its own binds renamed where `taken` has its name:
/// `'r` is `'r1` (or `'r2`, ..), a name that neither `taken` nor `pred` has. The `for<..>` of the
/// predicate binds its names in all of it, and the one of the bound in the trait only.
fn rename_apart(pred: &mut TraitPred, taken: &HashSet<String>) {
    struct Rename(HashMap<String, syn::Lifetime>);
    impl VisitMut for Rename {
        fn visit_lifetime_mut(&mut self, lt: &mut syn::Lifetime) {
            if let Some(new) = self.0.get(&lt.to_string()) {
                *lt = syn::Lifetime::new(&new.to_string(), lt.span());
            }
        }
    }
    let mut used = lifetime_names(&pred.to_predicate());
    used.extend(taken.iter().cloned());
    let mut fresh = |binder: &BoundLifetimes| {
        let mut renames = HashMap::new();
        for name in binder_names(Some(binder)) {
            if taken.contains(&name) {
                let new = (1..)
                    .map(|k| format!("{}{}", name, k))
                    .find(|new| !used.contains(new))
                    .expect("a free name");
                used.insert(new.clone());
                renames.insert(
                    name,
                    syn::Lifetime::new(&new, proc_macro2::Span::call_site()),
                );
            }
        }
        Rename(renames)
    };
    if let Some(binder) = &pred.binder {
        let mut rename = fresh(binder);
        if !rename.0.is_empty() {
            rename.visit_bound_lifetimes_mut(pred.binder.as_mut().expect("checked above"));
            rename.visit_type_mut(&mut pred.ty);
            rename.visit_path_mut(&mut pred.path);
        }
    }
    if let Some(binder) = &pred.bound_binder {
        let mut rename = fresh(binder);
        if !rename.0.is_empty() {
            rename.visit_bound_lifetimes_mut(pred.bound_binder.as_mut().expect("checked above"));
            rename.visit_path_mut(&mut pred.path);
        }
    }
}

/// The names of the lifetimes that `tokens` name, where they bind them too (`'r`).
fn lifetime_names(tokens: &impl ToTokens) -> HashSet<String> {
    fn walk(tokens: TokenStream, out: &mut HashSet<String>) {
        let mut iter = tokens.into_iter().peekable();
        while let Some(tt) = iter.next() {
            match tt {
                TokenTree::Punct(p) if p.as_char() == '\'' => {
                    if let Some(TokenTree::Ident(ident)) = iter.peek() {
                        out.insert(format!("'{}", ident));
                        iter.next();
                    }
                }
                TokenTree::Group(group) => walk(group.stream(), out),
                _ => {}
            }
        }
    }
    let mut out = HashSet::new();
    walk(tokens.to_token_stream(), &mut out);
    out
}

/// Whether `tokens` name `Self` (as in `Self::E`, which is left once `Self` the type is replaced).
pub(crate) fn mentions_self(tokens: &impl ToTokens) -> bool {
    fn walk(tokens: TokenStream) -> bool {
        tokens.into_iter().any(|tt| match tt {
            TokenTree::Ident(ident) => ident == "Self",
            TokenTree::Group(group) => walk(group.stream()),
            _ => false,
        })
    }
    walk(tokens.to_token_stream())
}

/// The qualified projections that `pred` names (`<Stmt as Tr<A>>::Error`), each as the projection
/// and its trait bound (`Stmt: Tr<A>`).
fn projections(pred: &WherePredicate) -> Vec<(Type, TraitPred)> {
    struct Find(Vec<(Type, TraitPred)>);
    impl<'ast> syn::visit::Visit<'ast> for Find {
        fn visit_type_path(&mut self, tp: &'ast TypePath) {
            if let Some(qself) = &tp.qself {
                if qself.position > 0 {
                    let path = Path {
                        leading_colon: tp.path.leading_colon,
                        segments: tp
                            .path
                            .segments
                            .iter()
                            .take(qself.position)
                            .cloned()
                            .collect(),
                    };
                    self.0.push((
                        Type::Path(tp.clone()),
                        TraitPred {
                            binder: None,
                            bound_binder: None,
                            ty: (*qself.ty).clone(),
                            path,
                        },
                    ));
                }
            }
            syn::visit::visit_type_path(self, tp);
        }
        fn visit_expr(&mut self, _: &'ast syn::Expr) {}
    }
    let mut find = Find(Vec::new());
    syn::visit::Visit::visit_where_predicate(&mut find, pred);
    find.0
}

/// An error at the first predicate of `generics` that names an associated type of a trait bound
/// for which `on_cycle` holds: one on the cycle of the impl that `generics` are of. rustc must
/// prove the trait bound to read the type, and that needs the impl again (`E0275`).
pub(crate) fn check_projections(
    generics: &Generics,
    mut on_cycle: impl FnMut(&TraitPred) -> bool,
) -> Result<(), Failure> {
    for pred in generics_predicates(generics) {
        for (projection, bound) in projections(&pred) {
            if on_cycle(&bound) {
                let bound = display(&bound.to_predicate());
                return Err(Failure::spanned(
                    &pred,
                    format!(
                        "decycle: this bound names `{}`, an associated type of `{bound}`, which is \
                         on a cycle with this impl",
                        display(&projection)
                    ),
                )
                .help(format!(
                    "rustc must prove `{bound}` to read the type, which needs this impl again \
                     (`E0275`); once the cycle is broken, rustc reads the type from the impl that \
                     proves it, so leave the bound out, or bound the type that impl gives it"
                )));
            }
        }
    }
    Ok(())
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
    (key(&ty), args)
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
pub(crate) fn map_generics(
    generics: &mut Generics,
    mut f: impl FnMut(&TraitPred) -> Option<Vec<TraitPred>>,
) {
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
                            if r.binder.is_none() && binder.is_none() && key(&r.ty) == key(bounded)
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
pub(crate) fn dedup(generics: &mut Generics) {
    let mut seen = HashSet::new();
    for param in generics.params.iter() {
        if let GenericParam::Type(tp) = param {
            for bound in &tp.bounds {
                seen.insert(format!("|{}|{}", key(&tp.ident), key(bound)));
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
                        pt.lifetimes.as_ref().map_or(String::new(), key),
                        key(&pt.bounded_ty)
                    );
                    pt.bounds = std::mem::take(&mut pt.bounds)
                        .into_iter()
                        .filter(|bound| seen.insert(format!("{}|{}", prefix, key(bound))))
                        .collect();
                    if !pt.bounds.is_empty() {
                        preds.push(WherePredicate::Type(pt));
                    }
                }
                other => {
                    if seen.insert(key(&other)) {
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

/// Drop each trait bound of `generics` that a bound under `for<..>` in its `where` clause states
/// already: `&'r u8: Show` beside `for<'x> &'x u8: Show`, or a second `for<'y> &'y u8: Show`. rustc
/// finds the two ambiguous (`E0283`). A cycle's bound carried into an impl that writes an instance
/// of it gives such a pair. The impl's parameters are fixed names (`&'r T` is an instance of
/// `for<'x> &'x T`), `Self` is `self_ty`, and the two must have the same associated-type
/// constraints (`Show<Out = u8>`).
pub(crate) fn drop_instances(generics: &mut Generics, self_ty: &Type) {
    let Some(wc) = &generics.where_clause else {
        return;
    };
    let read = |pred: &TraitPred| {
        let mut pred = pred.clone();
        super::ReplaceSelf(self_ty).visit_type_mut(&mut pred.ty);
        super::ReplaceSelf(self_ty).visit_path_mut(&mut pred.path);
        pred
    };
    // The bounds under a `for<..>` of the predicate, in order.
    let general: Vec<TraitPred> = split_predicates(wc.predicates.iter())
        .0
        .iter()
        .filter(|pred| pred.binder.is_some() && pred.bound_binder.is_none())
        .map(read)
        .collect();
    if general.is_empty() {
        return;
    }
    // The impl's parameters are not variables: only the lifetimes of the `for<..>` are.
    let fixed = Params::of_params(std::iter::empty());
    // Whether one of the first `upto` of `general` states `ty: path`.
    let stated = |ty: &Type, path: &Path, upto: usize| {
        let instance = read(&TraitPred {
            binder: None,
            bound_binder: None,
            ty: ty.clone(),
            path: path.clone(),
        });
        general[..upto].iter().any(|g| {
            let vars = Params::of_params(
                g.binder
                    .iter()
                    .flat_map(|b| &b.lifetimes)
                    .filter(|p| matches!(p, GenericParam::Lifetime(_))),
            );
            let mut matcher = Matcher::new(&vars, &fixed, Reading::Premises);
            let (g_path, g_constraints) = without_constraints(&g.path);
            let (path, constraints) = without_constraints(&instance.path);
            let as_type = |path: Path| Type::Path(TypePath { qself: None, path });
            matcher.ty(&g.ty, &instance.ty)
                && matcher.ty(&as_type(g_path), &as_type(path))
                && same_constraints(&mut matcher, &vars, &g_constraints, &constraints)
        })
    };
    let mut seen = 0;
    for param in generics.params.iter_mut() {
        if let GenericParam::Type(tp) = param {
            let ty = ident_type(&tp.ident);
            tp.bounds = std::mem::take(&mut tp.bounds)
                .into_iter()
                .filter(|bound| match bound {
                    TypeParamBound::Trait(tb)
                        if tb.lifetimes.is_none()
                            && matches!(tb.modifier, TraitBoundModifier::None) =>
                    {
                        !stated(&ty, &tb.path, general.len())
                    }
                    _ => true,
                })
                .collect();
            if tp.bounds.is_empty() {
                tp.colon_token = None;
            }
        }
    }
    let wc = generics.where_clause.as_mut().expect("checked above");
    let mut preds = Punctuated::<WherePredicate, Token![,]>::new();
    for pred in std::mem::take(&mut wc.predicates) {
        let WherePredicate::Type(mut pt) = pred else {
            preds.push(pred);
            continue;
        };
        let under = pt.lifetimes.is_some();
        pt.bounds = std::mem::take(&mut pt.bounds)
            .into_iter()
            .filter(|bound| match bound {
                TypeParamBound::Trait(tb) if matches!(tb.modifier, TraitBoundModifier::None) => {
                    if tb.lifetimes.is_some() {
                        return true;
                    }
                    // One under `for<..>` is stated only by one before it.
                    let upto = if under { seen } else { general.len() };
                    let keep = !stated(&pt.bounded_ty, &tb.path, upto);
                    if under {
                        seen += 1;
                    }
                    keep
                }
                _ => true,
            })
            .collect();
        if !pt.bounds.is_empty() {
            preds.push(WherePredicate::Type(pt));
        }
    }
    wc.predicates = preds;
    if wc.predicates.is_empty() {
        generics.where_clause = None;
    }
}

/// `path` without the associated-item constraints of its last segment (`Show<Out = u8>` is
/// `Show`), and those constraints.
fn without_constraints(path: &Path) -> (Path, Vec<GenericArgument>) {
    let mut path = path.clone();
    let mut constraints = Vec::new();
    if let Some(last) = path.segments.last_mut() {
        if let PathArguments::AngleBracketed(args) = &mut last.arguments {
            let (kept, taken): (Vec<_>, Vec<_>) =
                std::mem::take(&mut args.args).into_iter().partition(|arg| {
                    matches!(
                        arg,
                        GenericArgument::Lifetime(_)
                            | GenericArgument::Type(_)
                            | GenericArgument::Const(_)
                    )
                });
            constraints = taken;
            args.args = kept.into_iter().collect();
            if args.args.is_empty() {
                last.arguments = PathArguments::None;
            }
        }
    }
    (path, constraints)
}

/// Whether the constraints `general` and `instance` are the same, one for one by name, the types
/// of `general` matched by `matcher`. Others than `Out = X` must be spelled alike, and name none of
/// `vars`.
fn same_constraints(
    matcher: &mut Matcher,
    vars: &Params,
    general: &[GenericArgument],
    instance: &[GenericArgument],
) -> bool {
    let named = |arg: &GenericArgument| match arg {
        GenericArgument::AssocType(a) => Some(a.ident.to_string()),
        GenericArgument::AssocConst(a) => Some(a.ident.to_string()),
        GenericArgument::Constraint(c) => Some(c.ident.to_string()),
        _ => None,
    };
    general.len() == instance.len()
        && instance.iter().all(|t| {
            let Some(g) = general.iter().find(|g| named(g) == named(t)) else {
                return false;
            };
            match (g, t) {
                (GenericArgument::AssocType(g), GenericArgument::AssocType(t)) => {
                    key(&g.generics) == key(&t.generics) && matcher.ty(&g.ty, &t.ty)
                }
                _ => {
                    key(g) == key(t)
                        && lifetime_names(g)
                            .iter()
                            .all(|name| !vars.lifetimes.contains(name))
                }
            }
        })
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
/// ([`module_sized_types`]). An error for an impl whose bounds grow without end.
pub(crate) fn solve(
    traits: &[AnnouncedTrait],
    announced: &[AnnouncedType],
    impls: &[ItemImpl],
    sized_types: &HashSet<String>,
) -> Result<TokenStream, Failure> {
    let normalized: Vec<ItemImpl> = impls
        .iter()
        .map(|im| super::normalized(&super::name_elided(im)))
        .collect();
    let solver = Solver::new(traits, &normalized, announced, sized_types);
    let rewritten = impls
        .iter()
        .zip(&normalized)
        .map(|(im, normalized)| solver.rewrite(im, normalized))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(quote! { #(#rewritten)* })
}
