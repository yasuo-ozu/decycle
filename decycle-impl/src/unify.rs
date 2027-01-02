//! A first-order matcher of an impl header against what an impl is asked to prove, and the
//! substitution of the impl's parameters it yields. Two readers share it: `crate::premise_flow`,
//! which carries premises along a cycle's bounds, and the ranked engine's re-entry registration
//! check (`ranked::finalize::reachable_side_bounds_ok`). And, at the end, a unifier of two sides'
//! headers at once (`unify_paths`), for `analysis::analyze_items`.
//!
//! The pattern is the header, with its impl's generic parameters as variables. The target is a
//! bound or an obligation in another impl's terms. A match (`Subst`) makes the pattern the target.
//! `Apply` then spells the reached impl's premises in those terms.
//!
//! The two readers must read a header differently (`Reading`). Carried premises go into a `where`
//! clause, so lifetimes and const parameters are mapped like types. The registration check
//! compares by spelling through a registry that erases lifetimes, so it ignores lifetimes.

use std::collections::HashSet;
use syn::punctuated::Punctuated;
use syn::visit::Visit;
use syn::visit_mut::VisitMut;
use syn::{
    BoundLifetimes, Expr, GenericArgument, GenericParam, Ident, ItemImpl, Lifetime, Path,
    PathArguments, Token, Type, TypeParamBound, TypePath, WherePredicate,
};
use template_quote::ToTokens;

use crate::names::strip_parens;

pub(crate) fn spelling(p: &impl ToTokens) -> String {
    p.to_token_stream().to_string()
}

/// How `Matcher` reads a header against a target, and how `Apply` substitutes the match.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reading {
    /// For `premise_flow`. Every generic parameter is a variable. `(T)`, invisible groups and a
    /// no-op `self::` are seen through. A target that elides its arguments fixes none of the
    /// pattern's. References, pointers, slices, arrays and tuples are taken apart. Any other node
    /// matches only when spelled alike and naming no parameter of either side. A receiver's
    /// parameter spelled like a concrete item of the pattern is the parameter, not the item. The
    /// substitution parenthesizes a type where needed, and maps `T::Out` only through a type
    /// parameter of the receiver.
    Premises,
    /// For the ranked registration check. Only type parameters are variables. Lifetimes are
    /// ignored (the re-entry registry erases them). A path is compared argument for argument (a
    /// const argument by spelling). References, tuples, parentheses and `<T as Tr>::X` are taken
    /// apart. Any other node matches when spelled alike. The substitution replaces a parameter
    /// only where it is the whole type.
    Registration,
}

/// An impl's generic parameters: `names` its type and const parameters, `consts` the const ones,
/// `lifetimes` its lifetime parameters (spelled `'a`).
#[derive(Clone)]
pub(crate) struct Params {
    pub(crate) names: HashSet<String>,
    pub(crate) consts: HashSet<String>,
    pub(crate) lifetimes: HashSet<String>,
}

impl Params {
    pub(crate) fn of(im: &ItemImpl) -> Self {
        Self::of_params(&im.generics.params)
    }

    /// The parameters among `params`.
    pub(crate) fn of_params<'p>(params: impl IntoIterator<Item = &'p GenericParam>) -> Self {
        let mut p = Params::none();
        for param in params {
            match param {
                GenericParam::Type(t) => {
                    p.names.insert(t.ident.to_string());
                }
                GenericParam::Const(c) => {
                    p.names.insert(c.ident.to_string());
                    p.consts.insert(c.ident.to_string());
                }
                GenericParam::Lifetime(l) => {
                    p.lifetimes.insert(l.lifetime.to_string());
                }
            }
        }
        p
    }

    fn none() -> Self {
        Params {
            names: HashSet::new(),
            consts: HashSet::new(),
            lifetimes: HashSet::new(),
        }
    }

    /// The type parameters `idents` as the only variables (for `Reading::Registration`).
    #[cfg(feature = "unroll_traits")]
    fn types(idents: &HashSet<Ident>) -> Self {
        let mut p = Params::none();
        p.names = idents.iter().map(|i| i.to_string()).collect();
        p
    }

    /// The parameter `ty` names, when `ty` is just one bare parameter name.
    fn type_var(&self, ty: &Type) -> Option<String> {
        let Type::Path(TypePath { qself: None, path }) = ty else {
            return None;
        };
        let ident = path.get_ident()?.to_string();
        self.names.contains(&ident).then_some(ident)
    }

    pub(crate) fn mentioned_by(&self, names: &Names) -> bool {
        names.idents.iter().any(|i| self.names.contains(i))
            || names.lifetimes.iter().any(|l| self.lifetimes.contains(l))
    }
}

/// What a parameter of the reached impl stands for in the impl reaching it.
#[derive(Clone)]
pub(crate) enum Value {
    Type(Type),
    Const(Expr),
    Lifetime(Lifetime),
}

impl Value {
    fn render(&self) -> String {
        match self {
            Value::Type(t) => spelling(t),
            Value::Const(e) => spelling(e),
            Value::Lifetime(l) => spelling(l),
        }
    }
}

/// A mapping from a reached impl's parameters (by name; a lifetime as `'a`) to what they stand for.
pub(crate) type Subst = std::collections::HashMap<String, Value>;

/// The names a syntax node mentions.
#[derive(Default)]
pub(crate) struct Names {
    /// Every ident (types, consts, path segments, traits) but a lifetime's.
    pub(crate) idents: HashSet<String>,
    /// Every lifetime, `'a`.
    pub(crate) lifetimes: HashSet<String>,
    /// The lifetimes a `for<..>` inside the node binds.
    pub(crate) bound: HashSet<String>,
    /// The node holds tokens this visitor cannot see into (a macro, verbatim tokens).
    pub(crate) opaque: bool,
}

impl Names {
    pub(crate) fn of_predicate(p: &WherePredicate) -> Self {
        let mut n = Names::default();
        n.visit_where_predicate(p);
        n
    }
    fn of_type(t: &Type) -> Self {
        let mut n = Names::default();
        n.visit_type(t);
        n
    }
    fn of_expr(e: &Expr) -> Self {
        let mut n = Names::default();
        n.visit_expr(e);
        n
    }
    pub(crate) fn of_value(v: &Value) -> Self {
        match v {
            Value::Type(t) => Names::of_type(t),
            Value::Const(e) => Names::of_expr(e),
            Value::Lifetime(l) => {
                let mut n = Names::default();
                n.visit_lifetime(l);
                n
            }
        }
    }
}

impl Visit<'_> for Names {
    fn visit_ident(&mut self, i: &proc_macro2::Ident) {
        self.idents.insert(i.to_string());
    }
    // Not recursing: the default would report the lifetime's ident as an ident.
    fn visit_lifetime(&mut self, lt: &Lifetime) {
        self.lifetimes.insert(lt.to_string());
    }
    fn visit_bound_lifetimes(&mut self, b: &BoundLifetimes) {
        for p in &b.lifetimes {
            if let GenericParam::Lifetime(l) = p {
                self.bound.insert(l.lifetime.to_string());
            }
        }
        syn::visit::visit_bound_lifetimes(self, b);
    }
    fn visit_macro(&mut self, m: &syn::Macro) {
        self.opaque = true;
        syn::visit::visit_macro(self, m);
    }
    fn visit_type(&mut self, t: &Type) {
        if let Type::Verbatim(_) = t {
            self.opaque = true;
        }
        syn::visit::visit_type(self, t);
    }
    fn visit_expr(&mut self, e: &Expr) {
        if let Expr::Verbatim(_) = e {
            self.opaque = true;
        }
        syn::visit::visit_expr(self, e);
    }
    fn visit_type_param_bound(&mut self, b: &TypeParamBound) {
        if let TypeParamBound::Verbatim(_) = b {
            self.opaque = true;
        }
        syn::visit::visit_type_param_bound(self, b);
    }
}

// ----- the registration check's entry points ----------------------------------------------------

/// Match `pattern` (type parameters `vars` free) against `concrete`, as the registration check
/// reads it.
#[cfg(feature = "unroll_traits")]
pub(crate) fn unify_type(vars: &HashSet<Ident>, pattern: &Type, concrete: &Type) -> Option<Subst> {
    let (vars, receiver) = (Params::types(vars), Params::none());
    let mut m = Matcher::new(&vars, &receiver, Reading::Registration);
    m.ty(pattern, concrete).then_some(m.subst)
}

/// `unify_type` of a candidate impl against an obligation, on both its self type and its trait
/// arguments. A parameter may be fixed only by a trait argument: `impl<T> Cast<T> for A` against
/// `A: Cast<i64>` binds `T = i64`.
#[cfg(feature = "unroll_traits")]
pub(crate) fn unify_obligation(
    vars: &HashSet<Ident>,
    cand_self: &Type,
    cand_targs: &[GenericArgument],
    obl_self: &Type,
    obl_targs: &[GenericArgument],
) -> Option<Subst> {
    let (vars, receiver) = (Params::types(vars), Params::none());
    let mut m = Matcher::new(&vars, &receiver, Reading::Registration);
    let (cand_targs, obl_targs): (Vec<_>, Vec<_>) =
        (cand_targs.iter().collect(), obl_targs.iter().collect());
    (m.ty(cand_self, obl_self) && m.positional(&cand_targs, &obl_targs)).then_some(m.subst)
}

/// `ty` with `subst` applied as the registration check reads it: each parameter that is a whole
/// type is replaced.
#[cfg(feature = "unroll_traits")]
pub(crate) fn substitute(ty: &Type, subst: &Subst) -> Type {
    let vars = Params::none();
    let mut apply = Apply::new(subst, &vars, &vars, Reading::Registration);
    let mut t = ty.clone();
    apply.visit_type_mut(&mut t);
    t
}

// ----- matching ---------------------------------------------------------------------------------

/// First-order matching of a pattern (an impl's header, with parameters `vars` as variables)
/// against a target in the receiving impl's terms (parameters `receiver`). It fails on anything it
/// cannot prove syntactically, which reads as "this impl is not reached".
pub(crate) struct Matcher<'a> {
    vars: &'a Params,
    receiver: &'a Params,
    reading: Reading,
    pub(crate) subst: Subst,
}

impl<'a> Matcher<'a> {
    pub(crate) fn new(vars: &'a Params, receiver: &'a Params, reading: Reading) -> Self {
        Matcher {
            vars,
            receiver,
            reading,
            subst: Subst::new(),
        }
    }

    fn bind(&mut self, var: String, value: Value) -> bool {
        match self.subst.get(&var) {
            Some(old) => old.render() == value.render(),
            None => {
                self.subst.insert(var, value);
                true
            }
        }
    }

    pub(crate) fn ty(&mut self, p: &Type, t: &Type) -> bool {
        let registration = self.reading == Reading::Registration;
        let (p, t) = if registration {
            (p, t)
        } else {
            (strip_parens(p), strip_parens(t))
        };
        if let Some(var) = self.vars.type_var(p) {
            return self.bind(var, Value::Type(t.clone()));
        }
        match (p, t) {
            (Type::Path(pp), Type::Path(tp)) if pp.qself.is_none() && tp.qself.is_none() => {
                self.path(&pp.path, &tp.path)
            }
            (Type::Reference(pr), Type::Reference(tr)) => {
                pr.mutability.is_some() == tr.mutability.is_some()
                    && (registration
                        || self.opt_lifetime(pr.lifetime.as_ref(), tr.lifetime.as_ref()))
                    && self.ty(&pr.elem, &tr.elem)
            }
            (Type::Tuple(pt), Type::Tuple(tt)) => {
                pt.elems.len() == tt.elems.len()
                    && pt.elems.iter().zip(&tt.elems).all(|(a, b)| self.ty(a, b))
            }
            _ if registration => match (p, t) {
                (Type::Paren(pp), _) => self.ty(&pp.elem, t),
                (_, Type::Paren(tp)) => self.ty(p, &tp.elem),
                (
                    Type::Path(TypePath {
                        qself: Some(pq),
                        path: pp,
                    }),
                    Type::Path(TypePath {
                        qself: Some(tq),
                        path: tp,
                    }),
                ) => pq.position == tq.position && self.ty(&pq.ty, &tq.ty) && self.segments(pp, tp),
                _ => spelling(p) == spelling(t),
            },
            (Type::Ptr(pp), Type::Ptr(tp)) => {
                pp.mutability.is_some() == tp.mutability.is_some() && self.ty(&pp.elem, &tp.elem)
            }
            (Type::Slice(ps), Type::Slice(ts)) => self.ty(&ps.elem, &ts.elem),
            (Type::Array(pa), Type::Array(ta)) => {
                self.ty(&pa.elem, &ta.elem) && self.expr(&pa.len, &ta.len)
            }
            _ => self.opaque(
                &Names::of_type(p),
                &Names::of_type(t),
                spelling(p) == spelling(t),
            ),
        }
    }

    fn path(&mut self, p: &Path, t: &Path) -> bool {
        if self.reading == Reading::Registration {
            return self.segments(p, t);
        }
        // `self::Foo` is `Foo`.
        let (mut p, mut t) = (p.clone(), t.clone());
        crate::names::strip_leading_self(&mut p);
        crate::names::strip_leading_self(&mut t);
        // A variable that is not the whole type (`T::Out`) cannot be matched by its shape.
        if p.segments
            .first()
            .is_some_and(|s| self.vars.names.contains(&s.ident.to_string()))
        {
            return false;
        }
        // The pattern names a concrete item here. A receiver parameter spelled the same is
        // something else.
        if t.get_ident()
            .is_some_and(|i| self.receiver.names.contains(&i.to_string()))
        {
            return false;
        }
        self.segments(&p, &t)
    }

    /// Two paths segment for segment: the same idents, and arguments that match.
    fn segments(&mut self, p: &Path, t: &Path) -> bool {
        p.leading_colon.is_some() == t.leading_colon.is_some()
            && p.segments.len() == t.segments.len()
            && p.segments
                .iter()
                .zip(&t.segments)
                .all(|(ps, ts)| ps.ident == ts.ident && self.args(&ps.arguments, &ts.arguments))
    }

    pub(crate) fn args(&mut self, p: &PathArguments, t: &PathArguments) -> bool {
        match (p, t) {
            (PathArguments::None, PathArguments::None) => true,
            (PathArguments::AngleBracketed(pa), PathArguments::AngleBracketed(ta)) => {
                if self.reading == Reading::Registration {
                    let (pa, ta): (Vec<_>, Vec<_>) =
                        (pa.args.iter().collect(), ta.args.iter().collect());
                    self.positional(&pa, &ta)
                } else {
                    self.arg_list(&pa.args, &ta.args)
                }
            }
            _ if self.reading == Reading::Registration => false,
            (PathArguments::None, PathArguments::AngleBracketed(ta)) => {
                self.arg_list(&Punctuated::new(), &ta.args)
            }
            (PathArguments::AngleBracketed(pa), PathArguments::None) => {
                self.arg_list(&pa.args, &Punctuated::new())
            }
            (PathArguments::Parenthesized(pa), PathArguments::Parenthesized(ta)) => {
                pa.inputs.len() == ta.inputs.len()
                    && pa.inputs.iter().zip(&ta.inputs).all(|(a, b)| self.ty(a, b))
                    && match (&pa.output, &ta.output) {
                        (syn::ReturnType::Default, syn::ReturnType::Default) => true,
                        (syn::ReturnType::Type(_, a), syn::ReturnType::Type(_, b)) => self.ty(a, b),
                        _ => false,
                    }
            }
            _ => false,
        }
    }

    /// Arguments by kind: lifetimes pairwise (unless the target elides them all), then type and
    /// const arguments pairwise. An associated-item constraint in the target (`Tr<T, Out = u8>`)
    /// selects no impl and is ignored. One in the pattern is not understood.
    fn arg_list(
        &mut self,
        p: &Punctuated<GenericArgument, Token![,]>,
        t: &Punctuated<GenericArgument, Token![,]>,
    ) -> bool {
        let mut p_lts = Vec::new();
        let mut p_rest = Vec::new();
        for a in p {
            match a {
                GenericArgument::Lifetime(l) => p_lts.push(l),
                GenericArgument::Type(_) | GenericArgument::Const(_) => p_rest.push(a),
                _ => return false,
            }
        }
        let mut t_lts = Vec::new();
        let mut t_rest = Vec::new();
        for a in t {
            match a {
                GenericArgument::Lifetime(l) => t_lts.push(l),
                GenericArgument::Type(_) | GenericArgument::Const(_) => t_rest.push(a),
                _ => {}
            }
        }
        // A target that elides its lifetimes fixes none of the pattern's.
        if !t_lts.is_empty()
            && (p_lts.len() != t_lts.len()
                || !p_lts.iter().zip(&t_lts).all(|(a, b)| self.lifetime(a, b)))
        {
            return false;
        }
        p_rest.len() == t_rest.len() && p_rest.iter().zip(&t_rest).all(|(a, b)| self.arg(a, b))
    }

    /// Arguments as the registration check reads them: argument for argument, a lifetime against
    /// any lifetime, a const argument by spelling.
    fn positional(&mut self, p: &[&GenericArgument], t: &[&GenericArgument]) -> bool {
        p.len() == t.len()
            && p.iter().zip(t).all(|(a, b)| match (a, b) {
                (GenericArgument::Type(a), GenericArgument::Type(b)) => self.ty(a, b),
                (GenericArgument::Lifetime(_), GenericArgument::Lifetime(_)) => true,
                (GenericArgument::Const(a), GenericArgument::Const(b)) => {
                    spelling(a) == spelling(b)
                }
                _ => false,
            })
    }

    fn arg(&mut self, p: &GenericArgument, t: &GenericArgument) -> bool {
        match (p, t) {
            (GenericArgument::Type(pt), GenericArgument::Type(tt)) => self.ty(pt, tt),
            // A const parameter, spelled as a bare name, against a const expression.
            (GenericArgument::Type(pt), GenericArgument::Const(te)) => match self.vars.type_var(pt)
            {
                Some(var) if self.vars.consts.contains(&var) => {
                    self.bind(var, Value::Const(te.clone()))
                }
                _ => false,
            },
            (GenericArgument::Const(pe), GenericArgument::Const(te)) => self.expr(pe, te),
            _ => false,
        }
    }

    fn expr(&mut self, p: &Expr, t: &Expr) -> bool {
        if let Expr::Path(ep) = p {
            if ep.qself.is_none() {
                if let Some(ident) = ep.path.get_ident() {
                    let var = ident.to_string();
                    if self.vars.consts.contains(&var) {
                        return self.bind(var, Value::Const(t.clone()));
                    }
                }
            }
        }
        self.opaque(
            &Names::of_expr(p),
            &Names::of_expr(t),
            spelling(p) == spelling(t),
        )
    }

    fn lifetime(&mut self, p: &Lifetime, t: &Lifetime) -> bool {
        let var = p.to_string();
        if self.vars.lifetimes.contains(&var) {
            return self.bind(var, Value::Lifetime(t.clone()));
        }
        // `'_` in an impl header is a fresh lifetime of its own: anything matches it.
        p.ident == "_" || (var == t.to_string() && !self.receiver.lifetimes.contains(&var))
    }

    fn opt_lifetime(&mut self, p: Option<&Lifetime>, t: Option<&Lifetime>) -> bool {
        match (p, t) {
            (Some(p), Some(t)) => self.lifetime(p, t),
            (None, _) => true,
            // The target elides it: nothing to bind. A named lifetime of the pattern (`'static`)
            // cannot be shown to match.
            (Some(p), None) => self.vars.lifetimes.contains(&p.to_string()) || p.ident == "_",
        }
    }

    /// Two nodes this matcher does not take apart. They match when spelled the same and neither
    /// names a parameter: the pattern's would need binding, and the receiver's means something
    /// else.
    fn opaque(&self, p: &Names, t: &Names, same: bool) -> bool {
        same && !p.opaque
            && !t.opaque
            && !self.vars.mentioned_by(p)
            && !self.receiver.mentioned_by(t)
    }
}

// ----- substituting -----------------------------------------------------------------------------

/// Replace the reached impl's parameters (`vars`) by what `subst` maps them to, in the terms of
/// the impl with parameters `receiver`. `failed` is set when one cannot be spelled
/// (`Reading::Premises` only).
pub(crate) struct Apply<'a> {
    subst: &'a Subst,
    vars: &'a Params,
    receiver: &'a Params,
    reading: Reading,
    pub(crate) failed: bool,
}

impl<'a> Apply<'a> {
    pub(crate) fn new(
        subst: &'a Subst,
        vars: &'a Params,
        receiver: &'a Params,
        reading: Reading,
    ) -> Self {
        Apply {
            subst,
            vars,
            receiver,
            reading,
            failed: false,
        }
    }

    /// What the parameter `ident` maps to, when it is one.
    fn value(&mut self, ident: &proc_macro2::Ident) -> Option<&Value> {
        let name = ident.to_string();
        if !self.vars.names.contains(&name) {
            return None;
        }
        let v = self.subst.get(&name);
        if v.is_none() {
            self.failed = true;
        }
        v
    }

    /// The receiver's type parameter that `v` is, if it is one. In a type, a `T::Out` shorthand
    /// can be said only through such a parameter: through a concrete type it is ambiguous
    /// (`Leaf::Out`, E0223), and through a type with arguments it is not a path (`Vec<U>::Out`).
    fn receiver_param(&self, v: &Value) -> Option<proc_macro2::Ident> {
        let Value::Type(_) = v else {
            return None;
        };
        let ident = plain_name(v)?;
        let name = ident.to_string();
        (self.receiver.names.contains(&name) && !self.receiver.consts.contains(&name))
            .then_some(ident)
    }
}

/// The ident a value is, when it is spelled as one plain name.
fn plain_name(v: &Value) -> Option<proc_macro2::Ident> {
    match v {
        Value::Type(Type::Path(TypePath { qself: None, path })) => path.get_ident().cloned(),
        Value::Const(Expr::Path(ep)) if ep.qself.is_none() => ep.path.get_ident().cloned(),
        _ => None,
    }
}

/// `ty`, parenthesized if it could not otherwise stand where a type parameter stood (`&'a T` with
/// `T` = `dyn A + B`).
pub(crate) fn parenthesize(ty: Type) -> Type {
    match ty {
        Type::TraitObject(_) | Type::ImplTrait(_) => Type::Paren(syn::TypeParen {
            paren_token: Default::default(),
            elem: Box::new(ty),
        }),
        other => other,
    }
}

impl VisitMut for Apply<'_> {
    fn visit_type_mut(&mut self, ty: &mut Type) {
        if self.reading == Reading::Registration {
            // Only a parameter that is the whole type, as written: `T::Out` stays as it is.
            if let Type::Path(TypePath { qself: None, path }) = ty {
                if let Some(Value::Type(t)) = path
                    .get_ident()
                    .and_then(|i| self.subst.get(&i.to_string()))
                {
                    *ty = t.clone();
                    return;
                }
            }
            return syn::visit_mut::visit_type_mut(self, ty);
        }
        if let Type::Path(TypePath { qself: None, path }) = ty {
            if path.leading_colon.is_none() {
                if let Some(first) = path.segments.first() {
                    let whole = path.segments.len() == 1 && first.arguments.is_none();
                    let ident = first.ident.clone();
                    match self.value(&ident).cloned() {
                        Some(Value::Type(t)) if whole => {
                            *ty = parenthesize(t);
                            return;
                        }
                        // `T::Out`: only when `T` maps to a type parameter of the receiver.
                        Some(v) if !whole => match self.receiver_param(&v) {
                            Some(name) => path.segments[0].ident = name,
                            None => {
                                self.failed = true;
                                return;
                            }
                        },
                        // A const parameter here is a generic argument, which
                        // `visit_generic_argument_mut` handles. Nothing else can be spelled here.
                        Some(_) => {
                            self.failed = true;
                            return;
                        }
                        None => {}
                    }
                }
            }
        }
        syn::visit_mut::visit_type_mut(self, ty);
    }

    // The registration reading's `vars` are empty, so the three below leave its match alone.

    fn visit_generic_argument_mut(&mut self, arg: &mut GenericArgument) {
        if let GenericArgument::Type(Type::Path(TypePath { qself: None, path })) = arg {
            if let Some(ident) = path.get_ident().cloned() {
                if let Some(Value::Const(e)) = self.value(&ident).cloned() {
                    *arg = GenericArgument::Const(match e {
                        Expr::Lit(_) | Expr::Block(_) => e,
                        other => syn::parse_quote!({ #other }),
                    });
                    return;
                }
            }
        }
        syn::visit_mut::visit_generic_argument_mut(self, arg);
    }

    fn visit_expr_mut(&mut self, e: &mut Expr) {
        if let Expr::Path(ep) = e {
            if ep.qself.is_none() && ep.path.leading_colon.is_none() {
                if let Some(first) = ep.path.segments.first() {
                    let whole = ep.path.segments.len() == 1 && first.arguments.is_none();
                    let ident = first.ident.clone();
                    match self.value(&ident).cloned() {
                        Some(Value::Const(c)) if whole => {
                            *e = match c {
                                Expr::Lit(_) | Expr::Path(_) | Expr::Block(_) | Expr::Paren(_) => c,
                                other => syn::parse_quote!((#other)),
                            };
                            return;
                        }
                        Some(v) => match plain_name(&v) {
                            Some(name) => ep.path.segments[0].ident = name,
                            None => {
                                self.failed = true;
                                return;
                            }
                        },
                        None => {}
                    }
                }
            }
        }
        syn::visit_mut::visit_expr_mut(self, e);
    }

    fn visit_lifetime_mut(&mut self, lt: &mut Lifetime) {
        let name = lt.to_string();
        if !self.vars.lifetimes.contains(&name) {
            return;
        }
        match self.subst.get(&name) {
            Some(Value::Lifetime(l)) => *lt = l.clone(),
            _ => self.failed = true,
        }
    }
}

// ----- unifying two headers ---------------------------------------------------------------------

/// Whether the paths `a` and the paths `b`, pairwise, can be made equal by one substitution of the
/// generic parameters of both sides: `a_params` are the parameters `a` is written in, and
/// `b_params` those of `b`. For `analysis::analyze_items`: a bound of one impl (its bounded type
/// and trait) against the header of another.
///
/// This is first-order unification. The two sides' parameters are renamed apart first, so a `T` of
/// one side is not the `T` of the other, nor a type named `T`. Type and const parameters are
/// variables, and one substitution must serve both sides, with an occurs check (`T` and `Vec<T>` do
/// not unify). So `Stmt<S, u8>: Tr<A>` in `impl<S, A>` unifies with
/// `impl<T, B> Tr<Vec<B>> for Stmt<u16, T>` (`S = u16`, `T = u8`, `A = Vec<B>`), which neither side
/// can be made alone.
///
/// Lifetime parameters are variables too. `'_` and an elided lifetime unify with any lifetime, and
/// any other lifetime (`'static`, one a `for<..>` binds) only with itself. Within a list of
/// arguments, lifetimes are compared only when both sides write them.
///
/// Paths unify segment for segment: the same idents (a leading `self::` left out), and arguments
/// that unify. References, pointers, slices, arrays (their length as a const) and tuples are taken
/// apart. Any other type (`_`, `impl Trait`, `dyn Trait`, a function type, a qualified path, a
/// projection `T::Out`) unifies only with a type spelled alike that names no parameter of either
/// side, as `Matcher` reads them, and a macro or verbatim tokens with nothing. An associated-item
/// constraint (`Out = u8`) is left out. The two lists must have the same number of type and const
/// arguments.
pub(crate) fn unify_paths(
    a_params: &Punctuated<GenericParam, Token![,]>,
    a: &[&Path],
    b_params: &Punctuated<GenericParam, Token![,]>,
    b: &[&Path],
) -> bool {
    let mut taken = Names::default();
    for path in a.iter().chain(b) {
        taken.visit_path(path);
    }
    let mut unifier = Unifier::default();
    let mut a_rename = Rename::apart(a_params, "a", &taken, &mut unifier);
    let mut b_rename = Rename::apart(b_params, "b", &taken, &mut unifier);
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            let (mut a, mut b) = ((*a).clone(), (*b).clone());
            a_rename.visit_path_mut(&mut a);
            b_rename.visit_path_mut(&mut b);
            unifier.path(&a, &b)
        })
}

/// One side's generic parameters, renamed to names no other ident has.
struct Rename {
    /// Type and const parameters, by name, with their new idents.
    names: std::collections::HashMap<String, Ident>,
    /// Lifetime parameters, `'a`, with their new lifetimes.
    lifetimes: std::collections::HashMap<String, Lifetime>,
}

impl Rename {
    /// Renames `params` to `__<side><n>_<name>`-like names that no ident in `taken` starts like,
    /// and makes each a variable of `unifier`.
    fn apart(
        params: &Punctuated<GenericParam, Token![,]>,
        side: &str,
        taken: &Names,
        unifier: &mut Unifier,
    ) -> Self {
        let mut prefix = format!("__{side}");
        while taken.idents.iter().any(|i| i.starts_with(&prefix))
            || taken.lifetimes.iter().any(|l| l[1..].starts_with(&prefix))
        {
            prefix.push('_');
        }
        let mut rename = Rename {
            names: std::collections::HashMap::new(),
            lifetimes: std::collections::HashMap::new(),
        };
        for (n, param) in params.iter().enumerate() {
            match param {
                GenericParam::Type(t) => {
                    let new = Ident::new(&format!("{prefix}{n}"), t.ident.span());
                    unifier.vars.insert(new.to_string());
                    rename.names.insert(t.ident.to_string(), new);
                }
                GenericParam::Const(c) => {
                    let new = Ident::new(&format!("{prefix}{n}"), c.ident.span());
                    unifier.vars.insert(new.to_string());
                    unifier.consts.insert(new.to_string());
                    rename.names.insert(c.ident.to_string(), new);
                }
                GenericParam::Lifetime(l) => {
                    let new = Lifetime::new(&format!("'{prefix}{n}"), l.lifetime.span());
                    unifier.lifetimes.insert(new.to_string());
                    rename.lifetimes.insert(l.lifetime.to_string(), new);
                }
            }
        }
        rename
    }

    /// The new ident of a path that starts with a parameter (`T`, `T::Out`).
    fn first_segment(&self, path: &mut Path) {
        if path.leading_colon.is_some() {
            return;
        }
        if let Some(first) = path.segments.first_mut() {
            if let Some(new) = self.names.get(&first.ident.to_string()) {
                first.ident = new.clone();
            }
        }
    }
}

impl VisitMut for Rename {
    fn visit_type_path_mut(&mut self, tp: &mut TypePath) {
        if tp.qself.is_none() {
            self.first_segment(&mut tp.path);
        }
        syn::visit_mut::visit_type_path_mut(self, tp);
    }

    fn visit_expr_path_mut(&mut self, ep: &mut syn::ExprPath) {
        if ep.qself.is_none() {
            self.first_segment(&mut ep.path);
        }
        syn::visit_mut::visit_expr_path_mut(self, ep);
    }

    fn visit_lifetime_mut(&mut self, lt: &mut Lifetime) {
        if let Some(new) = self.lifetimes.get(&lt.to_string()) {
            *lt = new.clone();
        }
    }
}

/// First-order unification over both sides' parameters, renamed apart: see [`unify_paths`].
#[derive(Default)]
struct Unifier {
    /// Type and const variables.
    vars: HashSet<String>,
    /// The const ones among `vars`.
    consts: HashSet<String>,
    /// Lifetime variables, `'a`.
    lifetimes: HashSet<String>,
    subst: std::collections::HashMap<String, Value>,
}

impl Unifier {
    /// The variable `ty` is, when it is one bare variable name.
    fn var(&self, ty: &Type) -> Option<String> {
        let Type::Path(TypePath { qself: None, path }) = ty else {
            return None;
        };
        let name = path.get_ident()?.to_string();
        self.vars.contains(&name).then_some(name)
    }

    /// The const variable `e` is, when it is one bare variable name.
    fn const_var(&self, e: &Expr) -> Option<String> {
        let Expr::Path(ep) = e else {
            return None;
        };
        let name = ep.path.get_ident()?.to_string();
        (ep.qself.is_none() && self.consts.contains(&name)).then_some(name)
    }

    fn ty(&mut self, a: &Type, b: &Type) -> bool {
        let (a, b) = (strip_parens(a), strip_parens(b));
        if let Some(v) = self.var(a) {
            return self.bind(v, Value::Type(b.clone()));
        }
        if let Some(v) = self.var(b) {
            return self.bind(v, Value::Type(a.clone()));
        }
        match (a, b) {
            (Type::Path(pa), Type::Path(pb)) if pa.qself.is_none() && pb.qself.is_none() => {
                self.path(&pa.path, &pb.path)
            }
            (Type::Reference(ra), Type::Reference(rb)) => {
                ra.mutability.is_some() == rb.mutability.is_some()
                    && self.opt_lifetime(ra.lifetime.as_ref(), rb.lifetime.as_ref())
                    && self.ty(&ra.elem, &rb.elem)
            }
            (Type::Ptr(pa), Type::Ptr(pb)) => {
                pa.mutability.is_some() == pb.mutability.is_some() && self.ty(&pa.elem, &pb.elem)
            }
            (Type::Slice(sa), Type::Slice(sb)) => self.ty(&sa.elem, &sb.elem),
            (Type::Array(aa), Type::Array(ab)) => {
                self.ty(&aa.elem, &ab.elem) && self.expr(&aa.len, &ab.len)
            }
            (Type::Tuple(ta), Type::Tuple(tb)) => {
                ta.elems.len() == tb.elems.len()
                    && ta.elems.iter().zip(&tb.elems).all(|(a, b)| self.ty(a, b))
            }
            _ => self.opaque(
                &Names::of_type(a),
                &Names::of_type(b),
                spelling(a) == spelling(b),
            ),
        }
    }

    /// Two paths segment for segment, a leading `self::` left out. A path that starts with a
    /// variable but goes on (`T::Out`) is a projection, which cannot be taken apart.
    fn path(&mut self, a: &Path, b: &Path) -> bool {
        let (mut a, mut b) = (a.clone(), b.clone());
        crate::names::strip_leading_self(&mut a);
        crate::names::strip_leading_self(&mut b);
        let projection = |p: &Path| {
            p.leading_colon.is_none()
                && p.segments.len() > 1
                && self.vars.contains(&p.segments[0].ident.to_string())
        };
        if projection(&a) || projection(&b) {
            return false;
        }
        a.leading_colon.is_some() == b.leading_colon.is_some()
            && a.segments.len() == b.segments.len()
            && a.segments
                .iter()
                .zip(&b.segments)
                .all(|(sa, sb)| sa.ident == sb.ident && self.args(&sa.arguments, &sb.arguments))
    }

    fn args(&mut self, a: &PathArguments, b: &PathArguments) -> bool {
        fn list(args: &PathArguments) -> Option<&Punctuated<GenericArgument, Token![,]>> {
            match args {
                PathArguments::AngleBracketed(args) => Some(&args.args),
                PathArguments::None | PathArguments::Parenthesized(_) => None,
            }
        }
        let empty = Punctuated::new();
        match (a, b) {
            (PathArguments::Parenthesized(pa), PathArguments::Parenthesized(pb)) => {
                pa.inputs.len() == pb.inputs.len()
                    && pa.inputs.iter().zip(&pb.inputs).all(|(a, b)| self.ty(a, b))
                    && match (&pa.output, &pb.output) {
                        (syn::ReturnType::Default, syn::ReturnType::Default) => true,
                        (syn::ReturnType::Type(_, a), syn::ReturnType::Type(_, b)) => self.ty(a, b),
                        _ => false,
                    }
            }
            (PathArguments::Parenthesized(_), _) | (_, PathArguments::Parenthesized(_)) => false,
            _ => self.arg_list(list(a).unwrap_or(&empty), list(b).unwrap_or(&empty)),
        }
    }

    /// Lifetimes pairwise when both sides write them, then type and const arguments pairwise.
    /// Associated-item constraints are left out.
    fn arg_list(
        &mut self,
        a: &Punctuated<GenericArgument, Token![,]>,
        b: &Punctuated<GenericArgument, Token![,]>,
    ) -> bool {
        let lifetimes = |args: &Punctuated<GenericArgument, Token![,]>| -> Vec<Lifetime> {
            args.iter()
                .filter_map(|a| match a {
                    GenericArgument::Lifetime(l) => Some(l.clone()),
                    _ => None,
                })
                .collect()
        };
        let rest = |args: &Punctuated<GenericArgument, Token![,]>| -> Vec<GenericArgument> {
            args.iter()
                .filter(|a| matches!(a, GenericArgument::Type(_) | GenericArgument::Const(_)))
                .cloned()
                .collect()
        };
        let (a_lts, b_lts) = (lifetimes(a), lifetimes(b));
        if !a_lts.is_empty()
            && !b_lts.is_empty()
            && (a_lts.len() != b_lts.len()
                || !a_lts.iter().zip(&b_lts).all(|(a, b)| self.lifetime(a, b)))
        {
            return false;
        }
        let (a_rest, b_rest) = (rest(a), rest(b));
        a_rest.len() == b_rest.len() && a_rest.iter().zip(&b_rest).all(|(a, b)| self.arg(a, b))
    }

    fn arg(&mut self, a: &GenericArgument, b: &GenericArgument) -> bool {
        match (a, b) {
            (GenericArgument::Type(a), GenericArgument::Type(b)) => self.ty(a, b),
            (GenericArgument::Const(a), GenericArgument::Const(b)) => self.expr(a, b),
            // A const parameter written as a bare name is parsed as a type argument.
            (GenericArgument::Type(t), GenericArgument::Const(e))
            | (GenericArgument::Const(e), GenericArgument::Type(t)) => match self.var(t) {
                Some(v) => self.bind(v, Value::Const(e.clone())),
                None => self.opaque(
                    &Names::of_type(t),
                    &Names::of_expr(e),
                    spelling(t) == spelling(e),
                ),
            },
            _ => false,
        }
    }

    fn expr(&mut self, a: &Expr, b: &Expr) -> bool {
        if let Some(v) = self.const_var(a) {
            return self.bind(v, Value::Const(b.clone()));
        }
        if let Some(v) = self.const_var(b) {
            return self.bind(v, Value::Const(a.clone()));
        }
        self.opaque(
            &Names::of_expr(a),
            &Names::of_expr(b),
            spelling(a) == spelling(b),
        )
    }

    fn lifetime(&mut self, a: &Lifetime, b: &Lifetime) -> bool {
        if a.ident == "_" || b.ident == "_" {
            return true;
        }
        let (a_name, b_name) = (a.to_string(), b.to_string());
        if self.lifetimes.contains(&a_name) {
            return self.bind(a_name, Value::Lifetime(b.clone()));
        }
        if self.lifetimes.contains(&b_name) {
            return self.bind(b_name, Value::Lifetime(a.clone()));
        }
        a_name == b_name
    }

    fn opt_lifetime(&mut self, a: Option<&Lifetime>, b: Option<&Lifetime>) -> bool {
        match (a, b) {
            (Some(a), Some(b)) => self.lifetime(a, b),
            // An elided lifetime is any lifetime.
            _ => true,
        }
    }

    /// Bind the variable `v` to `value`, or unify `value` with what `v` is bound to already. A
    /// binding that would make a type contain itself fails.
    fn bind(&mut self, v: String, value: Value) -> bool {
        if let Some(bound) = self.subst.get(&v).cloned() {
            return match (bound, value) {
                (Value::Type(a), Value::Type(b)) => self.ty(&a, &b),
                (Value::Const(a), Value::Const(b)) => self.expr(&a, &b),
                (Value::Type(t), Value::Const(e)) | (Value::Const(e), Value::Type(t)) => {
                    self.arg(&GenericArgument::Type(t), &GenericArgument::Const(e))
                }
                (Value::Lifetime(a), Value::Lifetime(b)) => self.lifetime(&a, &b),
                _ => false,
            };
        }
        // A variable bound to itself, directly or through other variables, is no binding.
        let same = match &value {
            Value::Type(t) => self.var(t).is_some_and(|w| self.resolves_to(&w, &v)),
            Value::Const(e) => self.const_var(e).is_some_and(|w| self.resolves_to(&w, &v)),
            Value::Lifetime(l) => self.resolves_to(&l.to_string(), &v),
        };
        if same {
            return true;
        }
        if self.occurs(&v, &Names::of_value(&value)) {
            return false;
        }
        self.subst.insert(v, value);
        true
    }

    /// Whether the variable `w`, followed through the variables it is bound to, is `v`.
    fn resolves_to(&self, w: &str, v: &str) -> bool {
        let mut w = w.to_string();
        loop {
            if w == v {
                return true;
            }
            let next = match self.subst.get(&w) {
                Some(Value::Type(t)) => self.var(t),
                Some(Value::Const(e)) => self.const_var(e),
                Some(Value::Lifetime(l)) => Some(l.to_string()),
                None => None,
            };
            match next {
                Some(next) => w = next,
                None => return false,
            }
        }
    }

    /// Whether the variable `v` occurs in what `names` names, through the bindings too.
    fn occurs(&self, v: &str, names: &Names) -> bool {
        names.idents.iter().chain(&names.lifetimes).any(|name| {
            name == v
                || self
                    .subst
                    .get(name)
                    .is_some_and(|bound| self.occurs(v, &Names::of_value(bound)))
        })
    }

    /// Two nodes that are not taken apart: they unify when spelled alike and neither names a
    /// variable, as [`Matcher`] reads them. A macro or verbatim tokens unify with nothing.
    fn opaque(&self, a: &Names, b: &Names, same: bool) -> bool {
        let mentions = |n: &Names| {
            n.idents.iter().any(|i| self.vars.contains(i))
                || n.lifetimes.iter().any(|l| self.lifetimes.contains(l))
        };
        same && !a.opaque && !b.opaque && !mentions(a) && !mentions(b)
    }
}

#[cfg(test)]
mod tests {
    use super::unify_paths;
    use syn::{parse_quote, Generics, Path};

    /// Whether `a` (in `a_params`) and `b` (in `b_params`) unify.
    fn unify(a_params: Generics, a: &[Path], b_params: Generics, b: &[Path]) -> bool {
        let (a, b): (Vec<&Path>, Vec<&Path>) = (a.iter().collect(), b.iter().collect());
        unify_paths(&a_params.params, &a, &b_params.params, &b)
    }

    fn none() -> Generics {
        Generics::default()
    }

    /// One substitution serves both sides: `S = u16`, `T = u8`, `A = Vec<B>`. Neither side can be
    /// made the other by its own parameters alone.
    #[test]
    fn both_sides_are_solved_at_once() {
        assert!(unify(
            parse_quote!(<S, A>),
            &[parse_quote!(Stmt<S, u8>), parse_quote!(Tr<A>)],
            parse_quote!(<T, B>),
            &[parse_quote!(Stmt<u16, T>), parse_quote!(Tr<Vec<B>>)],
        ));
        // A binding is kept across the paths: `S = u16` in the type, so not `u8` in the trait.
        assert!(!unify(
            parse_quote!(<S>),
            &[parse_quote!(Stmt<S>), parse_quote!(Tr<S>)],
            none(),
            &[parse_quote!(Stmt<u16>), parse_quote!(Tr<u8>)],
        ));
        // Variables bound to variables: `A = B`, then `B = C`, then `C = u8`.
        assert!(unify(
            parse_quote!(<A>),
            &[parse_quote!(Triple<A, A, u8>)],
            parse_quote!(<B, C>),
            &[parse_quote!(Triple<B, C, C>)],
        ));
    }

    /// A variable cannot stand for a type that contains it, directly or through other variables.
    #[test]
    fn the_occurs_check_rejects_a_type_that_contains_itself() {
        assert!(!unify(
            parse_quote!(<U>),
            &[parse_quote!(Pair<U, Vec<U>>)],
            parse_quote!(<T>),
            &[parse_quote!(Pair<T, T>)],
        ));
        assert!(!unify(
            parse_quote!(<A>),
            &[parse_quote!(Triple<A, A, Vec<A>>)],
            parse_quote!(<B, C>),
            &[parse_quote!(Triple<B, C, C>)],
        ));
        // A variable and itself are no such type.
        assert!(unify(
            parse_quote!(<A>),
            &[parse_quote!(Pair<A, A>)],
            parse_quote!(<B>),
            &[parse_quote!(Pair<B, B>)],
        ));
    }

    /// The two sides' parameters are renamed apart: the `T` of one side is neither the `T` of the
    /// other nor a type named `T`.
    #[test]
    fn the_sides_are_renamed_apart() {
        assert!(unify(
            parse_quote!(<T>),
            &[parse_quote!(Pair<u16, T>)],
            parse_quote!(<T>),
            &[parse_quote!(Pair<T, u8>)],
        ));
        // Here `T` of the second side is a type, which the first side's `T` can stand for.
        assert!(unify(
            parse_quote!(<T>),
            &[parse_quote!(Pair<T, T>)],
            none(),
            &[parse_quote!(Pair<T, T>)],
        ));
        assert!(!unify(
            parse_quote!(<T>),
            &[parse_quote!(Pair<T, T>)],
            none(),
            &[parse_quote!(Pair<T, u8>)],
        ));
    }

    /// Nested types, arrays (their lengths too), tuples, slices, references and pointers are taken
    /// apart.
    #[test]
    fn compound_types_are_taken_apart() {
        let cases: [(Generics, Path, Path, bool); 9] = [
            (
                parse_quote!(<T>),
                parse_quote!(W<Vec<Box<T>>>),
                parse_quote!(W<Vec<Box<u8>>>),
                true,
            ),
            (
                parse_quote!(<T>),
                parse_quote!(W<Vec<Box<T>>>),
                parse_quote!(W<Vec<Rc<u8>>>),
                false,
            ),
            (
                parse_quote!(<T>),
                parse_quote!(W<[T; 2]>),
                parse_quote!(W<[u8; 2]>),
                true,
            ),
            (
                parse_quote!(<T>),
                parse_quote!(W<[T; 2]>),
                parse_quote!(W<[u8; 3]>),
                false,
            ),
            (
                parse_quote!(<A, B>),
                parse_quote!(W<(A, B)>),
                parse_quote!(W<(u8, u8)>),
                true,
            ),
            (
                parse_quote!(<A>),
                parse_quote!(W<(A, A)>),
                parse_quote!(W<(u8, u16)>),
                false,
            ),
            (
                parse_quote!(<'a, T>),
                parse_quote!(W<&'a [T]>),
                parse_quote!(W<&'static [u8]>),
                true,
            ),
            (
                parse_quote!(<T>),
                parse_quote!(W<&mut T>),
                parse_quote!(W<&T>),
                false,
            ),
            (
                parse_quote!(<T>),
                parse_quote!(W<*const T>),
                parse_quote!(W<*const u8>),
                true,
            ),
        ];
        for (params, a, b, expected) in cases {
            assert_eq!(
                unify(
                    params,
                    std::slice::from_ref(&a),
                    none(),
                    std::slice::from_ref(&b)
                ),
                expected,
                "{}",
                super::spelling(&a)
            );
        }
    }

    /// A const parameter unifies with a const argument, written as a bare name (a type argument to
    /// the parser) or in an array length, and keeps one value.
    #[test]
    fn const_parameters_are_variables() {
        let n: Generics = parse_quote!(<const N: usize>);
        assert!(unify(
            n.clone(),
            &[parse_quote!(A<N>)],
            none(),
            &[parse_quote!(A<2>)]
        ));
        assert!(unify(
            n.clone(),
            &[parse_quote!(A<N, N>)],
            none(),
            &[parse_quote!(A<2, 2>)]
        ));
        assert!(!unify(
            n.clone(),
            &[parse_quote!(A<N, N>)],
            none(),
            &[parse_quote!(A<2, 3>)]
        ));
        assert!(unify(
            n.clone(),
            &[parse_quote!(W<[u8; N]>)],
            none(),
            &[parse_quote!(W<[u8; 4]>)]
        ));
        assert!(unify(
            n,
            &[parse_quote!(A<N>)],
            parse_quote!(<const M: usize>),
            &[parse_quote!(A<M>)]
        ));
        assert!(!unify(
            none(),
            &[parse_quote!(A<2>)],
            none(),
            &[parse_quote!(A<3>)]
        ));
    }

    /// Lifetime parameters are variables, `'_` and an elided lifetime are any lifetime, and any
    /// other lifetime is only itself.
    #[test]
    fn lifetimes_are_variables_or_fixed_names() {
        let a: Generics = parse_quote!(<'a>);
        assert!(unify(
            a.clone(),
            &[parse_quote!(Sub<'a>)],
            none(),
            &[parse_quote!(Sub<'static>)]
        ));
        assert!(!unify(
            none(),
            &[parse_quote!(Sub<'r>)],
            none(),
            &[parse_quote!(Sub<'static>)]
        ));
        assert!(unify(
            none(),
            &[parse_quote!(Sub<'_>)],
            none(),
            &[parse_quote!(Sub<'static>)]
        ));
        assert!(unify(
            none(),
            &[parse_quote!(W<&u8>)],
            none(),
            &[parse_quote!(W<&'r u8>)]
        ));
        assert!(!unify(
            a,
            &[parse_quote!(Two<'a, 'a>)],
            none(),
            &[parse_quote!(Two<'r, 'static>)]
        ));
        // Lifetimes one side leaves out fix nothing.
        assert!(unify(
            none(),
            &[parse_quote!(Sub)],
            none(),
            &[parse_quote!(Sub<'static>)]
        ));
    }

    /// A type that is not taken apart unifies only with one spelled alike that names no parameter.
    /// A projection through a parameter (`T::Out`) is one, and a variable can stand for it.
    #[test]
    fn other_types_unify_when_spelled_alike_without_parameters() {
        let t: Generics = parse_quote!(<T>);
        let cases: [(Generics, Path, Path, bool); 7] = [
            (
                none(),
                parse_quote!(W<dyn Fn(u8)>),
                parse_quote!(W<dyn Fn(u8)>),
                true,
            ),
            (
                t.clone(),
                parse_quote!(W<dyn Fn(T)>),
                parse_quote!(W<dyn Fn(u8)>),
                false,
            ),
            (
                t.clone(),
                parse_quote!(W<dyn Fn(T)>),
                parse_quote!(W<dyn Fn(T)>),
                false,
            ),
            (none(), parse_quote!(W<_>), parse_quote!(W<_>), true),
            (none(), parse_quote!(W<_>), parse_quote!(W<u8>), false),
            (none(), parse_quote!(W<m!()>), parse_quote!(W<m!()>), false),
            (
                t.clone(),
                parse_quote!(W<T::Out>),
                parse_quote!(W<u8>),
                false,
            ),
        ];
        for (params, a, b, expected) in cases {
            assert_eq!(
                unify(
                    params,
                    std::slice::from_ref(&a),
                    none(),
                    std::slice::from_ref(&b)
                ),
                expected,
                "{}",
                super::spelling(&a)
            );
        }
        assert!(unify(
            parse_quote!(<X>),
            &[parse_quote!(W<X>)],
            t,
            &[parse_quote!(W<T::Out>)]
        ));
    }
}
