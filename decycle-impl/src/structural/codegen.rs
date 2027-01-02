//! Code generation: each member's terminator `__MTerm`, the trait impl on it, and the natural
//! type's delegating impl.

use super::*;
use crate::generics_fmt::{params_decl, params_use, wrap_angle, DeclBounds};
use crate::names::strip_parens;
use syn::punctuated::Punctuated;
use syn::visit::Visit;

/// An expression that reinterprets `self` as the same-layout `target`. `&self` and `&mut self` use
/// a pointer cast. Any other receiver (`self`, `Box<Self>`, `Pin<&mut Self>`, ...) casts the whole
/// value to its type with `Self` replaced by `target`.
fn receiver_cast(r: &syn::Receiver, target: &Type, nonce: u64) -> TokenStream {
    // Reuse the receiver's own `self` token, so hygiene matches even through `macro_rules!`.
    let self_tok = &r.self_token;
    if r.reference.is_some() {
        if r.mutability.is_some() {
            quote! { unsafe { &mut *(#self_tok as *mut Self as *mut #target) } }
        } else {
            quote! { unsafe { &*(#self_tok as *const Self as *const #target) } }
        }
    } else {
        let src = &r.ty;
        let dst = subst_self(&r.ty, target);
        let cast = cast_ident(nonce);
        quote! { unsafe { #cast::<#src, #dst>(#self_tok) } }
    }
}

/// Replace every `Self` type in `ty` with `replacement`, including inside `fn(&Self)`,
/// `dyn Fn(&Self)` and `impl Fn(&Self)`.
///
/// It does not enter an associated-type binding or constraint (`Tr<Out = Self>`), an expression
/// (array length, const argument), or a macro.
pub(crate) fn subst_self(ty: &Type, replacement: &Type) -> Type {
    struct SubstSelf<'a>(&'a Type);
    impl syn::visit_mut::VisitMut for SubstSelf<'_> {
        fn visit_type_mut(&mut self, ty: &mut Type) {
            match ty {
                Type::Path(tp) if tp.qself.is_none() && tp.path.is_ident("Self") => {
                    *ty = self.0.clone()
                }
                _ => syn::visit_mut::visit_type_mut(self, ty),
            }
        }
        fn visit_assoc_type_mut(&mut self, _: &mut syn::AssocType) {}
        fn visit_assoc_const_mut(&mut self, _: &mut syn::AssocConst) {}
        fn visit_constraint_mut(&mut self, _: &mut syn::Constraint) {}
        fn visit_expr_mut(&mut self, _: &mut syn::Expr) {}
    }
    let mut ty = ty.clone();
    syn::visit_mut::VisitMut::visit_type_mut(&mut SubstSelf(replacement), &mut ty);
    ty
}

/// The call that forwards `sig`'s method to `target` through `callee` (`<T as Tr>::m`). The
/// receiver and `Self`-typed arguments are cast to `target`, and the return value is cast back.
/// The method's type and const generics are turbofished, since some may not be inferable.
fn forward_call(
    callee: TokenStream,
    sig: &syn::Signature,
    target: &Type,
    ctx: &ProjCtx,
    nonce: u64,
) -> syn::Result<TokenStream> {
    let mut args: Vec<TokenStream> = sig
        .receiver()
        .map(|r| receiver_cast(r, target, nonce))
        .into_iter()
        .collect();
    args.extend(forward_args(sig, target, ctx, nonce)?);
    let margs = crate::generics_fmt::type_const_idents(&sig.generics);
    let call = quote!(#callee #(if !margs.is_empty()) { ::< #(#margs),* > } ( #(#args),* ));
    let cast = cast_ident(nonce);
    Ok(match &sig.output {
        ReturnType::Default => quote!(#call;),
        ReturnType::Type(..) => quote!(unsafe { #cast(#call) }),
    })
}

pub(crate) fn codegen_scc(model: &Model, scc: &Scc) -> syn::Result<TokenStream> {
    // One impl pair per impl block in the SCC. The terminator structs are emitted separately, once
    // per member.
    model
        .impls
        .iter()
        .filter(|im| scc.contains(&im.self_ident.to_string(), &im.trait_key))
        .map(|im| make_impls(model, scc, im))
        .collect()
}

/// `#[repr(transparent)] <vis> struct __MTerm<params>(<vis> M<params>) <where clause>;`, the
/// member's terminator. It has `M`'s visibility, so a private type is not exposed.
///
/// It keeps `M`'s inline bounds and `where` clause. Without them its field could be ill-formed,
/// and the E0277 would point at the generated struct.
pub(crate) fn make_term_item(member: &Adt, nonce: u64) -> TokenStream {
    let term = term_ident(&member.ident.to_string(), nonce);
    let m_id = &member.ident;
    let vis = &member.vis;
    let decl = params_decl(&member.generics, DeclBounds::Keep);
    let uses = params_use(&member.generics);
    let decl_angle = wrap_angle(&decl);
    let use_angle = wrap_angle(&uses);
    // Copy the type's `#[cfg]`s, so the terminator goes away with the type.
    let cfgs = crate::extract_cfg_attrs(&member.attrs);
    let where_clause = member.generics.where_clause.as_ref();
    quote! {
        #(#cfgs)*
        #[repr(transparent)]
        #[allow(dead_code)]
        #vis struct #term #decl_angle ( #vis #m_id #use_angle ) #where_clause ;
    }
}

fn make_impls(model: &Model, scc: &Scc, im: &ImplBlock) -> syn::Result<TokenStream> {
    let m = im.self_ident.to_string();
    let adt = model.adts.get(&m).unwrap();
    let m_ident = &adt.ident;
    let self_args = &im.self_args;
    let trait_path = im.item.trait_.as_ref().map(|(_, p, _)| p.clone()).unwrap();

    let term = term_ident(&m, model.nonce);
    let args = (!self_args.is_empty()).then(|| quote!(< #(#self_args),* >));
    let natural: Type = parse_quote!(#m_ident #args);
    let term_ty: Type = parse_quote!(#term #args);

    let (reduced, local, stripped_wrapped) = reduce_generics(&im.item, scc, model);
    let (impl_g, _, where_g) = reduced.split_for_impl();

    // Copy `unsafe impl` onto both trait impls. The local `__DecycleBody` trait is safe.
    let unsafety = &im.item.unsafety;

    let assertions: TokenStream = stripped_wrapped
        .iter()
        .map(|sw| emit_forwarding_assertion(sw, scc, &reduced, model))
        .collect();

    // Associated types and consts go on both impls, and into each `__DecycleBody` as declarations,
    // so `Self::Assoc` resolves in a body.
    let mut term_methods = TokenStream::new();
    let mut nat_methods = TokenStream::new();
    let mut assoc_items: Vec<&ImplItem> = Vec::new();
    for it in &im.item.items {
        match it {
            ImplItem::Fn(_) => {}
            ImplItem::Type(_) | ImplItem::Const(_) => {
                assoc_items.push(it);
                nat_methods.extend(it.to_token_stream());
                term_methods.extend(it.to_token_stream());
            }
            other => nat_methods.extend(other.to_token_stream()),
        }
    }

    // Methods. Each signature is first canonicalized against the trait declaration, so a `Self`
    // spelled as the concrete type reads `Self` again on the terminator.
    // Both emitters share one `ProjCtx`. If they disagreed, one side would cast an argument the
    // other forwards as is.
    let proj = ProjCtx::new(&assoc_items, &trait_path);
    let cx = ImplCx {
        natural: &natural,
        term_ty: &term_ty,
        local: &local,
        reduced: &reduced,
        assoc_items: &assoc_items,
        proj: &proj,
        trait_path: &trait_path,
        nonce: model.nonce,
    };
    for it in &im.item.items {
        if let ImplItem::Fn(f) = it {
            let decl_sig = model.trait_method_sig(&im.trait_key, &f.sig.ident);
            let f = match decl_sig {
                Some(d) => canonicalize_method_sig(f, d, &im.item.self_ty),
                None => {
                    // No declaration: reject a signature that spells the self type, rather than
                    // let E0053 name a generated type.
                    if !model.has_trait_decl(&im.trait_key) {
                        check_concrete_self_spelling(f, m_ident, &trait_path)?;
                    }
                    f.clone()
                }
            };
            term_methods.extend(rec_method(&f, decl_sig, &cx)?);
            nat_methods.extend(nat_method(&f, &cx)?);
        }
    }

    // Copy the `#[cfg]`s of both the impl and its self type, so the generated impls go away with
    // either.
    let mut cfgs = crate::extract_cfg_attrs(&im.item.attrs);
    cfgs.extend(crate::extract_cfg_attrs(&adt.attrs));

    Ok(quote! {
        #assertions
        #(#cfgs)*
        #unsafety impl #impl_g #trait_path for #term_ty #where_g {
            #term_methods
        }
        #(#cfgs)*
        #unsafety impl #impl_g #trait_path for #natural #where_g {
            #nat_methods
        }
    })
}

/// What emitting one method needs to know about its impl block.
struct ImplCx<'a> {
    /// `M<args>`.
    natural: &'a Type,
    /// `__MTerm<args>`.
    term_ty: &'a Type,
    /// Generics of each method's `__DecycleBody` trait and impl. Only wrapped cyclic predicates
    /// are dropped, so a bare cyclic bound still pins the body's generics.
    local: &'a syn::Generics,
    /// Generics of the terminator and natural impls: every cyclic predicate dropped.
    reduced: &'a syn::Generics,
    /// Associated types and consts.
    assoc_items: &'a [&'a ImplItem],
    proj: &'a ProjCtx,
    trait_path: &'a syn::Path,
    nonce: u64,
}

/// Re-spell `Self` in the impl signature wherever the trait declaration says `Self`.
///
/// `fn merge(&self, other: &A)` is legal in `impl Vis for A` for a declared `other: &Self`. On the
/// terminator, `Self` is `__ATerm`, so a copied `&A` no longer matches (E0053). Only positions the
/// declaration spells `Self` are rewritten, so a declared concrete `&A` stays.
fn canonicalize_method_sig(
    f: &syn::ImplItemFn,
    decl: &syn::Signature,
    self_ty: &Type,
) -> syn::ImplItemFn {
    let mut out = f.clone();
    // Only an explicitly typed receiver (`self: Box<A>`) needs a rewrite. syn makes up `&Self`
    // for a plain `&self` and prints the type only when `colon_token` is set.
    if let (Some(syn::FnArg::Receiver(r)), Some(syn::FnArg::Receiver(dr))) =
        (out.sig.inputs.first_mut(), decl.inputs.first())
    {
        if r.colon_token.is_some() {
            canon_self(&mut r.ty, &dr.ty, self_ty);
        }
    }
    // Typed parameters are matched by position.
    let typed = |a: &syn::FnArg| matches!(a, syn::FnArg::Typed(_));
    for (input, d) in out
        .sig
        .inputs
        .iter_mut()
        .filter(|a| typed(a))
        .zip(decl.inputs.iter().filter(|a| typed(a)))
    {
        if let (syn::FnArg::Typed(pt), syn::FnArg::Typed(d)) = (input, d) {
            canon_self(&mut pt.ty, &d.ty, self_ty);
        }
    }
    canon_self_output(&mut out.sig.output, &decl.output, self_ty);
    out
}

/// Walk an impl type and its declared type together. Replace the impl's type with `Self` where
/// the declaration says `Self` and the impl spells the self type.
fn canon_self(ty: &mut Type, decl_ty: &Type, self_ty: &Type) {
    // Keep the impl side's parens and groups (macro output arrives grouped).
    match ty {
        Type::Paren(p) => return canon_self(&mut p.elem, decl_ty, self_ty),
        Type::Group(g) => return canon_self(&mut g.elem, decl_ty, self_ty),
        _ => {}
    }
    let decl = strip_parens(decl_ty);
    if is_plain_self(decl) {
        if same_spelling(ty, self_ty) {
            *ty = parse_quote!(Self);
        }
        return;
    }
    match (ty, decl) {
        (Type::Reference(i), Type::Reference(d)) => canon_self(&mut i.elem, &d.elem, self_ty),
        (Type::Ptr(i), Type::Ptr(d)) => canon_self(&mut i.elem, &d.elem, self_ty),
        (Type::Slice(i), Type::Slice(d)) => canon_self(&mut i.elem, &d.elem, self_ty),
        (Type::Array(i), Type::Array(d)) => canon_self(&mut i.elem, &d.elem, self_ty),
        (Type::Tuple(i), Type::Tuple(d)) if i.elems.len() == d.elems.len() => {
            for (e, de) in i.elems.iter_mut().zip(&d.elems) {
                canon_self(e, de, self_ty);
            }
        }
        (Type::Path(i), Type::Path(d))
            if i.qself.is_none()
                && d.qself.is_none()
                && i.path.segments.len() == d.path.segments.len() =>
        {
            for (seg, dseg) in i.path.segments.iter_mut().zip(&d.path.segments) {
                canon_self_args(&mut seg.arguments, &dseg.arguments, self_ty);
            }
        }
        (Type::BareFn(i), Type::BareFn(d)) if i.inputs.len() == d.inputs.len() => {
            for (a, da) in i.inputs.iter_mut().zip(&d.inputs) {
                canon_self(&mut a.ty, &da.ty, self_ty);
            }
            canon_self_output(&mut i.output, &d.output, self_ty);
        }
        (Type::TraitObject(i), Type::TraitObject(d)) => {
            canon_self_bounds(&mut i.bounds, &d.bounds, self_ty)
        }
        (Type::ImplTrait(i), Type::ImplTrait(d)) => {
            canon_self_bounds(&mut i.bounds, &d.bounds, self_ty)
        }
        _ => {}
    }
}

fn canon_self_output(output: &mut ReturnType, decl: &ReturnType, self_ty: &Type) {
    if let (ReturnType::Type(_, t), ReturnType::Type(_, d)) = (output, decl) {
        canon_self(t, d, self_ty);
    }
}

/// `canon_self` through `<..>` and `Fn(..)` path arguments.
fn canon_self_args(args: &mut PathArguments, decl_args: &PathArguments, self_ty: &Type) {
    match (args, decl_args) {
        (PathArguments::AngleBracketed(i), PathArguments::AngleBracketed(d))
            if i.args.len() == d.args.len() =>
        {
            for (a, da) in i.args.iter_mut().zip(&d.args) {
                match (a, da) {
                    (GenericArgument::Type(t), GenericArgument::Type(dt)) => {
                        canon_self(t, dt, self_ty)
                    }
                    (GenericArgument::AssocType(at), GenericArgument::AssocType(dat)) => {
                        canon_self(&mut at.ty, &dat.ty, self_ty)
                    }
                    _ => {}
                }
            }
        }
        (PathArguments::Parenthesized(i), PathArguments::Parenthesized(d))
            if i.inputs.len() == d.inputs.len() =>
        {
            for (t, dt) in i.inputs.iter_mut().zip(&d.inputs) {
                canon_self(t, dt, self_ty);
            }
            canon_self_output(&mut i.output, &d.output, self_ty);
        }
        _ => {}
    }
}

/// `canon_self` through `dyn`/`impl Trait` bounds, matched by position.
fn canon_self_bounds(
    bounds: &mut Punctuated<syn::TypeParamBound, syn::Token![+]>,
    decl: &Punctuated<syn::TypeParamBound, syn::Token![+]>,
    self_ty: &Type,
) {
    if bounds.len() != decl.len() {
        return;
    }
    for (b, db) in bounds.iter_mut().zip(decl.iter()) {
        if let (syn::TypeParamBound::Trait(tb), syn::TypeParamBound::Trait(dtb)) = (b, db) {
            if tb.path.segments.len() != dtb.path.segments.len() {
                continue;
            }
            for (seg, dseg) in tb.path.segments.iter_mut().zip(dtb.path.segments.iter()) {
                canon_self_args(&mut seg.arguments, &dseg.arguments, self_ty);
            }
        }
    }
}

/// Are two types spelled the same? syn's `PartialEq` needs the `extra-traits` feature, which is
/// off, so compare rendered tokens. Groups are stripped first, so macro output still matches.
fn same_spelling(a: &Type, b: &Type) -> bool {
    strip_parens(a).to_token_stream().to_string() == strip_parens(b).to_token_stream().to_string()
}

/// For a `use`-imported trait there is no declaration to canonicalize against. A signature that
/// spells the self type is then probably a `Self` position, and would fail as E0053 on the
/// terminator impl. Reject it with a clear message.
///
/// Skipped when the trait path mentions the self type (`impl Tr<A> for A`). There `&A` may be the
/// trait's own type argument, not a `Self` position.
fn check_concrete_self_spelling(
    f: &syn::ImplItemFn,
    self_ident: &Ident,
    trait_path: &syn::Path,
) -> syn::Result<()> {
    let names: HashSet<String> = std::iter::once(self_ident.to_string()).collect();
    if path_mentions(trait_path, &names) {
        return Ok(());
    }
    let mut tys: Vec<&Type> = f
        .sig
        .inputs
        .iter()
        .filter_map(|a| match a {
            syn::FnArg::Typed(pt) => Some(&*pt.ty),
            _ => None,
        })
        .collect();
    if let ReturnType::Type(_, t) = &f.sig.output {
        tys.push(t);
    }
    for ty in tys {
        if type_mentions(ty, &names) {
            return Err(syn::Error::new_spanned(
                ty,
                format!(
                    "#[decycle(structural)]: this signature spells the concrete self type \
                     `{self_ident}` where the trait's declaration may say `Self`, and the trait is \
                     `use`-imported so decycle cannot check which it is. Spell `Self` here (the two \
                     mean the same inside this impl, but only `Self` carries over to the generated \
                     terminator impl), or move the trait declaration into this module.",
                ),
            ));
        }
    }
    Ok(())
}

/// Reject a method-level generic parameter or `where` predicate whose bound mentions `Self`.
///
/// Each method is emitted twice: on the terminator (`Self` is `__ATerm`) and as `__run` for the
/// natural type (`Self` is `A`). So `F: Fn(&Self)` would ask one `F` to be both `Fn(&__ATerm)` and
/// `Fn(&A)`. Rejecting it here avoids E0277s that name generated items.
///
/// Only bounds are checked. `where Self: Sized` bounds `Self` but does not mention it in a bound,
/// and works on both sides.
fn reject_self_mentioning_method_bounds(sig: &syn::Signature, ctx: &ProjCtx) -> syn::Result<()> {
    const MSG: &str = "#[decycle(structural)]: a method-level generic bound that mentions `Self` \
                       (e.g. `F: Fn(&Self)`) is not supported — the method is emitted both on the \
                       generated terminator (where `Self` is the terminator type) and, as the body \
                       holder, for the natural type, so one `F` would have to satisfy the bound at \
                       both. Take a concrete form the layout cast can reinterpret instead: \
                       `fn(&Self)` or `&dyn Fn(&Self)` (or use the ranked engine, `#[decycle]`, \
                       which supports the generic form).";
    for tp in sig.generics.type_params() {
        if bounds_mention_self_resolved(&tp.bounds, ctx) {
            return Err(syn::Error::new_spanned(tp, MSG));
        }
    }
    for pred in sig.generics.where_clause.iter().flat_map(|w| &w.predicates) {
        if let WherePredicate::Type(pt) = pred {
            if bounds_mention_self_resolved(&pt.bounds, ctx) {
                return Err(syn::Error::new_spanned(pred, MSG));
            }
        }
    }
    Ok(())
}

/// `bounds_mention_self` after resolving `Self::Assoc` projections. `F: Fn(&Self::Out)` mentions
/// `Self` with `type Out = Self`, and not with `type Out = i64`. An unresolvable projection counts
/// as mentioning `Self`, so the user sees the bound error, which names the real problem.
fn bounds_mention_self_resolved(
    bounds: &Punctuated<syn::TypeParamBound, syn::Token![+]>,
    ctx: &ProjCtx,
) -> bool {
    if !bounds_mention_self(bounds) {
        return false;
    }
    let mut resolved = bounds.clone();
    match normalize_in_bounds(&mut resolved, ctx, 0) {
        Ok(()) => bounds_mention_self(&resolved),
        Err(_) => true,
    }
}

/// True if `ty` contains an `impl Trait` whose bounds mention `Self` (`impl Fn(&Self)`). Its cast
/// target `impl Fn(&__Term)` cannot be named (E0562), unlike `fn(&Self)` or `dyn Fn(&Self)`.
fn has_self_mentioning_impl_trait(ty: &Type) -> bool {
    Seek::SelfImplTrait.finds(|f| f.visit_type(ty))
}

/// The method on the terminator. It declares a local trait `__DecycleBody` whose `__run` holds the
/// original body, implemented for the natural type. There `Self` is the natural type, so the body
/// is used as written, with no `self`/`Self` rewriting. The call casts the receiver to the natural
/// type and casts the result back.
fn rec_method(
    f: &syn::ImplItemFn,
    decl_sig: Option<&syn::Signature>,
    cx: &ImplCx,
) -> syn::Result<TokenStream> {
    // Here `reduced` means `cx.local`, and `outer` means `cx.reduced`.
    let ImplCx {
        natural,
        local: reduced,
        reduced: outer,
        assoc_items,
        proj: ctx,
        nonce,
        ..
    } = *cx;
    let attrs = &f.attrs;
    let vis = &f.vis;
    // `async fn` returns an opaque future. Casting one future type into another is unsound, and
    // the size guard misses it when the sizes match.
    if let Some(a) = &f.sig.asyncness {
        return Err(syn::Error::new_spanned(
            a,
            "#[decycle(structural)]: `async fn` is not supported — the returned future is an opaque \
             type the layout cast cannot reinterpret. Return a boxed future \
             (`-> Pin<Box<dyn Future<Output = ..>>>`) instead.",
        ));
    }
    // Return-position `impl Trait` is opaque too.
    if crate::finalize::sig_has_impl_trait_output(&f.sig) {
        return Err(syn::Error::new_spanned(
            &f.sig.output,
            "#[decycle(structural)]: return-position `impl Trait` is not supported — an opaque return \
             type the layout cast cannot reinterpret. Declare an associated type and return it instead \
             (e.g. `type Output; fn m(&self) -> Self::Output`), or return a concrete/boxed type.",
        ));
    }
    // Argument-position `impl Fn(&Self)` has no nameable cast target.
    for input in &f.sig.inputs {
        if let syn::FnArg::Typed(pt) = input {
            // Resolve `Self::Out` first: with `type Out = i64` the type is harmless.
            let nty = normalized(&pt.ty, ctx, 0)?;
            if has_self_mentioning_impl_trait(&nty) {
                return Err(syn::Error::new_spanned(
                    &pt.ty,
                    "#[decycle(structural)]: an argument-position `impl Trait` that mentions `Self` \
                     (e.g. `impl Fn(&Self)`) is not supported — its cast target is unnameable. Use a \
                     concrete form the layout cast can reinterpret: `fn(&Self)` or `&dyn Fn(&Self)`.",
                ));
            }
        }
    }
    // Check the declaration too, so `F: Fn(&A)` for a declared `F: Fn(&Self)` is caught.
    reject_self_mentioning_method_bounds(&f.sig, ctx)?;
    if let Some(d) = decl_sig {
        reject_self_mentioning_method_bounds(d, ctx)?;
    }
    // Pattern params (destructured, `mut`, `ref`) become fresh idents so the dispatch can forward
    // them; the patterns are rebound at the top of the body. A `mut self` is illegal in the
    // bodiless `__run` decl, so it is stripped and put back on the impl fn below.
    let (norm_sig, rebinds, receiver_mut) = normalize_sig(&f.sig, nonce);
    let outer_sig = &norm_sig;
    // Splice the statements, not the block: `{ { 1 } }` would trip `unused_braces`.
    let body_stmts = &f.block.stmts;

    let body_tr = body_ident(nonce);
    let run = run_ident(nonce);

    // `__run` has the same signature, with `Self` projections resolved. `<Self as Tr>::Out` would
    // need a `Self: Tr` bound that `__DecycleBody` does not have. The dispatch's cast target uses
    // the same resolved form, so decl, impl and call agree.
    let mut run_sig = norm_sig.clone();
    run_sig.ident = run.clone();
    for input in run_sig.inputs.iter_mut() {
        if let syn::FnArg::Typed(pt) = input {
            normalize_projections(&mut pt.ty, ctx, 0)?;
        }
    }
    normalize_in_output(&mut run_sig.output, ctx, 0)?;
    // The impl fn gets `mut self` back, so the body may mutate `self`. A by-value receiver's
    // binding mode may differ between a trait decl and its impl.
    let mut run_sig_impl = run_sig.clone();
    if let Some(m) = receiver_mut {
        if let Some(syn::FnArg::Receiver(r)) = run_sig_impl.inputs.first_mut() {
            r.mutability = Some(m);
        }
    }

    let (impl_g, _, where_g) = reduced.split_for_impl();
    let trait_g = wrap_angle(&params_decl(reduced, DeclBounds::Bare));
    let trait_where = body_trait_where(outer);
    let use_g = wrap_angle(&params_use(reduced));

    // Associated types are declared on the local trait, so `Self::Assoc` resolves in the body.
    // Consts are not: `A` implements both traits in that scope, so a `Self::K` declared by both
    // would be ambiguous (E0034). Types have no such problem.
    let assoc_types: Vec<&syn::ImplItemType> = assoc_items
        .iter()
        .filter_map(|it| match it {
            ImplItem::Type(t) => Some(t),
            _ => None,
        })
        .collect();

    let callee = quote!(< #natural as #body_tr #use_g >::#run);
    let dispatch = forward_call(callee, outer_sig, natural, ctx, nonce)?;

    let inline = inline_attr(attrs);
    // Only `#[track_caller]`, lint and hint attrs go on the terminator method and `__run`. So
    // `Location::caller()` passes through, and `#[allow(..)]` covers the body. Other attrs stay
    // on the natural method only: a `#[no_mangle]` would clash, and an attribute macro would
    // expand twice (E0407, duplicate `useless_deprecated`).
    let prop = crate::propagated_method_attrs(attrs);
    Ok(quote! {
        #inline #(#prop)* #vis #outer_sig {
            trait #body_tr #trait_g : Sized #trait_where {
                #(for t in &assoc_types) { #{assoc_decl(t)} }
                #run_sig ;
            }
            impl #impl_g #body_tr #use_g for #natural #where_g {
                #(#assoc_types)*
                // `run_sig_impl` carries the user's `mut self`.
                #(#prop)* #run_sig_impl { #(#rebinds)* #(#body_stmts)* }
            }
            #dispatch
        }
    })
}

/// The `where` clause of the local `__DecycleBody` trait declaration.
///
/// Its params are rendered `Bare`, since a param bound may be the cyclic one. But `__run`'s
/// signature may project through a param (`<Atom as Spanned>::Span`), which needs a bound. So
/// re-state the `reduced` predicates. They are cycle-free, and provable at the only call site,
/// the terminator impl. The body impl uses `local`, a superset, so it satisfies them.
///
/// The type params' inline bounds are re-stated too (`impl<H: Delims>` gives `H: Delims`), since a
/// predicate may project through such a param (`<H as Delims>::Open: Tr<A>`). A `?Sized` is kept:
/// the `Bare` params have no relaxation of their own, so it relaxes them as in the impl, just as a
/// `where H: ?Sized` is copied with the `where` clause.
///
/// Predicates whose bounds mention `Self` are skipped. `Self` is the terminator in the enclosing
/// impl but the natural type here, so the meaning would change.
fn body_trait_where(outer: &syn::Generics) -> TokenStream {
    let inline: Vec<WherePredicate> = outer
        .type_params()
        .filter(|tp| !tp.bounds.is_empty())
        .map(|tp| {
            let (ident, bounds) = (&tp.ident, &tp.bounds);
            parse_quote!(#ident: #bounds)
        })
        .collect();
    let preds: Vec<&WherePredicate> = inline
        .iter()
        .chain(outer.where_clause.iter().flat_map(|w| &w.predicates))
        .filter(|p| !matches!(p, WherePredicate::Type(pt) if bounds_mention_self(&pt.bounds)))
        .collect();
    quote!(#(if !preds.is_empty()) { where #(#preds),* })
}

/// The declaration form of an associated type: `type Out = i64;` becomes `type Out;`.
fn assoc_decl(t: &syn::ImplItemType) -> TokenStream {
    let (ig, _, wg) = t.generics.split_for_impl();
    quote! { type #{&t.ident} #ig #wg ; }
}

/// `#[inline]` for a dispatch shim, unless the method already has one (a duplicate trips
/// `unused_attributes`). This lets the shim chain collapse without LTO. The body lives in `__run`,
/// which gets no `#[inline]`.
fn inline_attr(attrs: &[Attribute]) -> TokenStream {
    quote!(#(if !attrs.iter().any(|a| a.path().is_ident("inline"))) { #[inline] })
}

/// The natural type's method. It forwards to the terminator's method through the layout cast.
fn nat_method(f: &syn::ImplItemFn, cx: &ImplCx) -> syn::Result<TokenStream> {
    let ImplCx {
        term_ty: closed_rec,
        trait_path,
        proj: ctx,
        nonce,
        ..
    } = *cx;
    let attrs = &f.attrs;
    let vis = &f.vis;
    // Drop the receiver's `mut`: this method only forwards.
    let (norm_sig, _, _) = normalize_sig(&f.sig, nonce);
    let sig = &norm_sig;
    let callee = quote!(< #closed_rec as #trait_path >::#{&sig.ident});
    let body = forward_call(callee, sig, closed_rec, ctx, nonce)?;
    let inline = inline_attr(attrs);
    Ok(quote! { #inline #(#attrs)* #vis #sig { #body } })
}

/// Re-wrap a `&dyn Fn(..)` argument that mentions `Self` for `target`.
///
/// Casting a trait object is unsound. `dyn Fn(&A)` and `dyn Fn(&ATerm)` are different traits, so
/// a transmuted wide pointer carries the wrong vtable (miri: "wrong trait in wide pointer
/// vtable"). The sizes match, so the size guard cannot catch it.
///
/// Instead, build a closure that takes `target`-side arguments and casts each one back before
/// calling the user's object. `&closure` coerces to `&dyn Fn(..)` normally, so the compiler makes
/// the vtable. The closure is a temporary, so there is no allocation.
///
/// Returns `Ok(None)` when `ty` is not a trait object; a plain `fn(&Self)` is safe to cast. Trait
/// objects that cannot be rebuilt this way are rejected.
fn dyn_fn_adapter(
    ty: &Type,
    target: &Type,
    id: &syn::Ident,
    nonce: u64,
) -> syn::Result<Option<TokenStream>> {
    // Only `&dyn ..` is rebuilt. Other trait-object shapes are rejected.
    let Type::Reference(r) = ty else {
        return match strip_parens(ty) {
            Type::TraitObject(_) => Err(syn::Error::new(
                ty.span(),
                "#[decycle(structural)]: a by-value or boxed trait object mentioning `Self` \
                 cannot be forwarded soundly (its vtable names a different trait once `Self` is \
                 substituted). Take it by shared reference (`&dyn Fn(&Self) -> _`), or use a \
                 generic parameter instead of a trait object.",
            )),
            _ => Ok(None),
        };
    };
    let Type::TraitObject(to) = strip_parens(&r.elem) else {
        return Ok(None);
    };
    if r.mutability.is_some() {
        return Err(syn::Error::new(
            ty.span(),
            "#[decycle(structural)]: `&mut dyn ..` mentioning `Self` cannot be forwarded soundly \
             (its vtable names a different trait once `Self` is substituted). Take it by shared \
             reference (`&dyn Fn(&Self) -> _`), or use a generic parameter instead.",
        ));
    }
    // Exactly one trait bound, written `Fn(..)`. Extra bounds (`+ Send`) are refused, since the
    // rebuilt closure would have to prove them.
    let mut fn_bound = None;
    for b in &to.bounds {
        match b {
            syn::TypeParamBound::Lifetime(_) => {}
            syn::TypeParamBound::Trait(tb) => {
                if fn_bound.is_some() {
                    fn_bound = None;
                    break;
                }
                fn_bound = Some(tb);
            }
            _ => {
                fn_bound = None;
                break;
            }
        }
    }
    let sugar = fn_bound.and_then(|tb| {
        let seg = tb.path.segments.last()?;
        match (&seg.arguments, seg.ident.to_string().as_str()) {
            (PathArguments::Parenthesized(pa), "Fn") => Some(pa),
            _ => None,
        }
    });
    let Some(pa) = sugar else {
        return Err(syn::Error::new(
            ty.span(),
            "#[decycle(structural)]: only `&dyn Fn(..)` trait objects mentioning `Self` can be \
             forwarded. `FnMut`/`FnOnce`, additional bounds such as `+ Send`, and user traits \
             mentioning `Self` would need a vtable for a trait that does not exist after `Self` \
             is substituted. Take a `&dyn Fn(&Self)` (rebuilt by coercion) or a `fn(&Self)` \
             pointer instead — a method-level generic parameter does NOT work here, because its \
             bound would mention `Self` and this engine emits the method on two different `Self` \
             types. (The ranked engine, `#[decycle]`, supports the generic form.)",
        ));
    };

    let cast = cast_ident(nonce);
    let mut params = Vec::new();
    let mut args = Vec::new();
    for (i, src_ty) in pa.inputs.iter().enumerate() {
        let p = syn::Ident::new(&format!("__dcl_adapt_{i}_{nonce:x}"), Span::call_site());
        let dst_ty = subst_self(src_ty, target);
        // The user's closure expects natural types, so cast each argument back.
        if mentions_self(src_ty) {
            args.push(quote! { unsafe { #cast::<#dst_ty, #src_ty>(#p) } });
        } else {
            args.push(quote! { #p });
        }
        params.push(quote! { #p: #dst_ty });
    }
    let call = quote! { #id(#(#args),*) };
    // A `Self`-mentioning result is cast the other way.
    let body = match &pa.output {
        syn::ReturnType::Type(_, rt) if mentions_self(rt) => {
            let dst_rt = subst_self(rt, target);
            quote! { unsafe { #cast::<#rt, #dst_rt>(#call) } }
        }
        _ => call,
    };
    Ok(Some(quote! { &move |#(#params),*| #body }))
}

/// Forward the non-receiver parameters. One whose type mentions `Self` (`other: &Self`) is cast to
/// `target`; others pass by name.
///
/// `Self` projections are resolved first. `s: Self::Out` is cast with `type Out = Self`, and
/// forwarded as is with `type Out = i64`.
fn forward_args(
    sig: &syn::Signature,
    target: &Type,
    ctx: &ProjCtx,
    nonce: u64,
) -> syn::Result<Vec<TokenStream>> {
    let mut out = Vec::new();
    let cast = cast_ident(nonce);
    for a in &sig.inputs {
        if let syn::FnArg::Typed(pt) = a {
            let id =
                match &*pt.pat {
                    syn::Pat::Ident(pi) => &pi.ident,
                    _ => return Err(syn::Error::new(
                        pt.span(),
                        "#[decycle(structural)]: only simple identifier parameters are supported",
                    )),
                };
            let ty = normalized(&pt.ty, ctx, 0)?;
            if mentions_self(&ty) {
                // A trait object must not be cast (wrong vtable); rebuild it by coercion.
                if let Some(adapter) = dyn_fn_adapter(&ty, target, id, nonce)? {
                    out.push(adapter);
                    continue;
                }
                // Other shapes (`Box<dyn ..>`, `&&dyn ..`, `fn(&dyn ..)`) cannot be rebuilt.
                if contains_self_dyn(&ty) {
                    return Err(syn::Error::new(
                        pt.ty.span(),
                        "#[decycle(structural)]: a trait object mentioning `Self` in this position \
                         cannot be forwarded soundly (its vtable would name a different trait once \
                         `Self` is substituted). Only a direct `&dyn Fn(..)` argument is rebuilt by \
                         coercion; use that or a `fn(..)` pointer. A method-level generic parameter \
                         is NOT an alternative here — its bound would mention `Self`, which this \
                         engine cannot carry to both copies of the method.",
                    ));
                }
                let dst = subst_self(&ty, target);
                out.push(quote! { unsafe { #cast::<#ty, #dst>(#id) } });
            } else {
                out.push(quote!(#id));
            }
        }
    }
    Ok(out)
}

/// Rewrite each parameter pattern other than a plain `ident: T` to a fresh ident. Then the
/// dispatch can forward by name, and the signature is legal in the bodiless `__run` decl
/// (patterns there trip E0642 or `patterns_in_fns_without_body`). Returns the new signature and
/// the `let <pattern> = <fresh>;` rebinds for the top of the body.
///
/// A by-value `mut self` is also a pattern. `self` cannot be rebound with `let`, so its `mut` is
/// stripped and returned as the third element, for the caller to put back on the impl fn.
/// `&mut self` is untouched: there `mut` is part of the type.
fn normalize_sig(
    sig: &syn::Signature,
    nonce: u64,
) -> (syn::Signature, Vec<TokenStream>, Option<syn::token::Mut>) {
    let mut renamed = sig.clone();
    let mut rebinds = Vec::new();
    let mut receiver_mut = None;
    for (i, input) in renamed.inputs.iter_mut().enumerate() {
        match input {
            syn::FnArg::Receiver(r) if r.reference.is_none() && r.mutability.is_some() => {
                receiver_mut = r.mutability.take();
            }
            syn::FnArg::Typed(pt) => {
                let is_plain_ident = matches!(&*pt.pat,
                    syn::Pat::Ident(pi)
                        if pi.subpat.is_none() && pi.by_ref.is_none() && pi.mutability.is_none());
                if !is_plain_ident {
                    let fresh = crate::arg_ident(i, nonce);
                    let orig = (*pt.pat).clone();
                    rebinds.push(quote! { let #orig = #fresh; });
                    *pt.pat = parse_quote!(#fresh);
                }
            }
            _ => {}
        }
    }
    (renamed, rebinds, receiver_mut)
}

/// What a `Finder` search looks for. The search covers all syntax it is given, including array
/// lengths, const arguments and attributes, but not macro tokens.
#[derive(Clone, Copy)]
enum Seek<'a> {
    /// `Self` as any path segment: `Self::Out`, `<Self as Tr>::Out`, `[u8; Self::N]`, ... This
    /// errs toward "mentions", since a missed `Self` is forwarded without a cast.
    SelfMention,
    /// A trait object whose bounds mention `Self`.
    SelfDyn,
    /// An `impl Trait` whose bounds mention `Self`.
    SelfImplTrait,
    /// One of these idents as the last segment of a path: `crate::m::A` names `A`.
    LastSegment(&'a HashSet<String>),
}

impl Seek<'_> {
    fn finds(self, visit: impl FnOnce(&mut Finder)) -> bool {
        let mut finder = Finder {
            seek: self,
            found: false,
        };
        visit(&mut finder);
        finder.found
    }
}

struct Finder<'a> {
    seek: Seek<'a>,
    found: bool,
}

impl<'ast> Visit<'ast> for Finder<'_> {
    fn visit_type(&mut self, ty: &'ast Type) {
        if self.found {
            return;
        }
        match (self.seek, ty) {
            (Seek::SelfDyn, Type::TraitObject(_)) | (Seek::SelfImplTrait, Type::ImplTrait(_))
                if mentions_self(ty) =>
            {
                self.found = true
            }
            _ => syn::visit::visit_type(self, ty),
        }
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        if self.found {
            return;
        }
        self.found = match self.seek {
            Seek::SelfMention => path.segments.iter().any(|seg| seg.ident == "Self"),
            Seek::LastSegment(idents) => path
                .segments
                .last()
                .is_some_and(|seg| idents.contains(&seg.ident.to_string())),
            Seek::SelfDyn | Seek::SelfImplTrait => false,
        };
        syn::visit::visit_path(self, path);
    }
}

fn mentions_self(ty: &Type) -> bool {
    Seek::SelfMention.finds(|f| f.visit_type(ty))
}

fn bounds_mention_self(bounds: &Punctuated<syn::TypeParamBound, syn::Token![+]>) -> bool {
    Seek::SelfMention.finds(|f| bounds.iter().for_each(|b| f.visit_type_param_bound(b)))
}

/// Does `ty` contain, anywhere, a trait object whose bounds mention `Self`? Such an object must
/// never reach the layout cast, because its vtable would name the wrong trait.
fn contains_self_dyn(ty: &Type) -> bool {
    Seek::SelfDyn.finds(|f| f.visit_type(ty))
}

/// Recursion cap for `normalize_projections`, so `type Out = Self::Out;` cannot hang the macro.
const MAX_PROJ_DEPTH: u8 = 16;

/// What is needed to resolve a `Self` projection at macro time: the impl's associated types and
/// its trait name.
struct ProjCtx {
    /// Name to (definition, whether it has its own generics).
    assoc: BTreeMap<String, (Type, bool)>,
    /// Matched against the trait of a `<Self as Tr>::Assoc` projection.
    trait_ident: String,
}

impl ProjCtx {
    fn new(assoc_items: &[&ImplItem], trait_path: &syn::Path) -> Self {
        let mut assoc = BTreeMap::new();
        for it in assoc_items {
            if let ImplItem::Type(t) = it {
                assoc.insert(
                    t.ident.to_string(),
                    (t.ty.clone(), !t.generics.params.is_empty()),
                );
            }
        }
        let trait_ident = trait_path
            .segments
            .last()
            .map(|s| s.ident.to_string())
            .unwrap_or_default();
        ProjCtx { assoc, trait_ident }
    }
}

/// Is `ty` (through parens and groups) exactly `Self`?
fn is_plain_self(ty: &Type) -> bool {
    matches!(strip_parens(ty),
        Type::Path(tp) if tp.qself.is_none() && tp.path.is_ident("Self"))
}

/// Replace each `Self` projection in `ty` with the impl's definition, recursively. This covers
/// `Self::Out`, `<Self as Tr>::Out` for this impl's trait, and chains like `Self::Out::Inner`.
/// It decides the cast (`type Out = Self` is cast, `type Out = i64` is not). It also keeps
/// `__run` legal, since `__DecycleBody` has no `Self: Tr` bound.
///
/// Projections it cannot resolve are rejected: an associated type not defined in this impl,
/// `<Self as OtherTrait>::X`, `<Box<Self> as Tr>::X`, and generic associated types.
fn normalize_projections(ty: &mut Type, ctx: &ProjCtx, depth: u8) -> syn::Result<()> {
    if depth > MAX_PROJ_DEPTH {
        return Err(syn::Error::new(
            ty.span(),
            "#[decycle(structural)]: recursion limit while resolving `Self::..` associated-type \
             projections (self-referential associated type definition?)",
        ));
    }
    match ty {
        Type::Path(tp) => {
            // `Self::Out[::Inner..]`
            if tp.qself.is_none()
                && tp.path.leading_colon.is_none()
                && tp.path.segments.len() >= 2
                && tp.path.segments[0].ident == "Self"
            {
                let segs: Vec<syn::PathSegment> =
                    tp.path.segments.iter().skip(1).cloned().collect();
                let span = tp.span();
                *ty = resolve_self_projection(&segs, span, ctx, depth)?;
                return Ok(());
            }
            let span = tp.qself.is_some().then(|| tp.span());
            if let (Some(q), Some(span)) = (&mut tp.qself, span) {
                normalize_projections(&mut q.ty, ctx, depth + 1)?;
                if is_plain_self(&q.ty) {
                    // `<Self as Tr>::Out[..]` (position ≥ 1) or `<Self>::Out[..]` (position 0).
                    if q.position >= 1 {
                        let tr_seg = &tp.path.segments[q.position - 1];
                        if tr_seg.ident != ctx.trait_ident {
                            return Err(syn::Error::new(
                                span,
                                format!(
                                    "#[decycle(structural)]: a `Self` projection through a \
                                     different trait (`<Self as {}>::..`) is not supported — the \
                                     generated terminator implements only this impl's trait, so \
                                     the projection would not resolve on it. Spell the concrete \
                                     type instead.",
                                    tr_seg.ident
                                ),
                            ));
                        }
                    }
                    let segs: Vec<syn::PathSegment> =
                        tp.path.segments.iter().skip(q.position).cloned().collect();
                    *ty = if segs.is_empty() {
                        (*q.ty).clone()
                    } else {
                        resolve_self_projection(&segs, span, ctx, depth)?
                    };
                    return Ok(());
                }
                if mentions_self(&q.ty) {
                    return Err(syn::Error::new(
                        span,
                        "#[decycle(structural)]: cannot resolve a qualified projection whose base \
                         mentions `Self` without being `Self` (e.g. `<Box<Self> as Tr>::Out`). \
                         Spell the concrete type instead.",
                    ));
                }
                // A base without `Self`: keep the projection and normalize its arguments.
            }
            for seg in tp.path.segments.iter_mut() {
                normalize_in_args(&mut seg.arguments, ctx, depth)?;
            }
            Ok(())
        }
        Type::Reference(r) => normalize_projections(&mut r.elem, ctx, depth),
        Type::Ptr(p) => normalize_projections(&mut p.elem, ctx, depth),
        Type::Array(a) => normalize_projections(&mut a.elem, ctx, depth),
        Type::Slice(s) => normalize_projections(&mut s.elem, ctx, depth),
        Type::Paren(p) => normalize_projections(&mut p.elem, ctx, depth),
        Type::Group(g) => normalize_projections(&mut g.elem, ctx, depth),
        // Rebuilt, not walked in place, so a trailing comma (`(A, B,)`) is dropped.
        Type::Tuple(t) => {
            t.elems = std::mem::take(&mut t.elems)
                .into_iter()
                .map(|mut e| normalize_projections(&mut e, ctx, depth).map(|()| e))
                .collect::<syn::Result<_>>()?;
            Ok(())
        }
        Type::BareFn(bf) => {
            for input in bf.inputs.iter_mut() {
                normalize_projections(&mut input.ty, ctx, depth)?;
            }
            normalize_in_output(&mut bf.output, ctx, depth)
        }
        Type::TraitObject(to) => normalize_in_bounds(&mut to.bounds, ctx, depth),
        Type::ImplTrait(it) => normalize_in_bounds(&mut it.bounds, ctx, depth),
        _ => Ok(()),
    }
}

fn normalized(ty: &Type, ctx: &ProjCtx, depth: u8) -> syn::Result<Type> {
    let mut ty = ty.clone();
    normalize_projections(&mut ty, ctx, depth)?;
    Ok(ty)
}

fn normalize_in_output(output: &mut ReturnType, ctx: &ProjCtx, depth: u8) -> syn::Result<()> {
    match output {
        ReturnType::Type(_, t) => normalize_projections(t, ctx, depth),
        ReturnType::Default => Ok(()),
    }
}

fn normalize_in_args(args: &mut PathArguments, ctx: &ProjCtx, depth: u8) -> syn::Result<()> {
    match args {
        PathArguments::AngleBracketed(ab) => {
            for a in ab.args.iter_mut() {
                match a {
                    GenericArgument::Type(t) => normalize_projections(t, ctx, depth)?,
                    GenericArgument::AssocType(at) => {
                        normalize_projections(&mut at.ty, ctx, depth)?
                    }
                    _ => {}
                }
            }
        }
        PathArguments::Parenthesized(p) => {
            for t in p.inputs.iter_mut() {
                normalize_projections(t, ctx, depth)?;
            }
            normalize_in_output(&mut p.output, ctx, depth)?;
        }
        PathArguments::None => {}
    }
    Ok(())
}

fn normalize_in_bounds(
    bounds: &mut Punctuated<syn::TypeParamBound, syn::Token![+]>,
    ctx: &ProjCtx,
    depth: u8,
) -> syn::Result<()> {
    for b in bounds.iter_mut() {
        if let syn::TypeParamBound::Trait(tb) = b {
            for seg in tb.path.segments.iter_mut() {
                normalize_in_args(&mut seg.arguments, ctx, depth)?;
            }
        }
    }
    Ok(())
}

/// Resolve `Self::segs[0]::segs[1]::..`. `segs[0]` must be an associated type defined in this
/// impl. Its definition becomes the base, and the rest project off it.
fn resolve_self_projection(
    segs: &[syn::PathSegment],
    span: Span,
    ctx: &ProjCtx,
    depth: u8,
) -> syn::Result<Type> {
    let first = &segs[0];
    let name = first.ident.to_string();
    let Some((def, has_generics)) = ctx.assoc.get(&name) else {
        return Err(syn::Error::new(
            span,
            format!(
                "#[decycle(structural)]: cannot resolve the projection `Self::{name}` — `{name}` \
                 is not an associated type defined in this impl (a supertrait's or another trait's \
                 associated type?), so the engine cannot tell whether it names the cycle type. \
                 Spell the concrete type instead.",
            ),
        ));
    };
    if *has_generics || !matches!(first.arguments, PathArguments::None) {
        return Err(syn::Error::new(
            span,
            format!(
                "#[decycle(structural)]: generic associated type projections (`Self::{name}<..>`) \
                 are not supported. Spell the concrete type instead.",
            ),
        ));
    }
    let base = normalized(def, ctx, depth + 1)?;
    if segs.len() == 1 {
        return Ok(base);
    }
    // `Self::Out::Inner`: keep resolving while the base is `Self` again.
    if is_plain_self(&base) {
        return resolve_self_projection(&segs[1..], span, ctx, depth + 1);
    }
    if mentions_self(&base) {
        return Err(syn::Error::new(
            span,
            "#[decycle(structural)]: cannot resolve a chained `Self` projection whose intermediate \
             type mentions `Self` without being `Self`. Spell the concrete type instead.",
        ));
    }
    // The base has no `Self`: emit `<base>::Rest` and let rustc resolve it.
    let path = syn::Path {
        leading_colon: None,
        segments: segs[1..].iter().cloned().collect(),
    };
    Ok(Type::Path(syn::TypePath {
        qself: Some(syn::QSelf {
            lt_token: Default::default(),
            ty: Box::new(base),
            position: 0,
            as_token: None,
            gt_token: Default::default(),
        }),
        path,
    }))
}

/// A stripped cyclic predicate on a wrapped member (`Box<Stmt>: Tr`).
pub(crate) struct StrippedWrapped {
    pub container: Type,
    pub trait_path: syn::Path,
}

/// Split an impl's generics in two, plus the stripped wrapped bounds:
///  * `reduced`: every cyclic predicate dropped. Used by the terminator and natural impls, so the
///    cycle is broken.
///  * `local`: only wrapped cyclic predicates dropped. Used by the `__DecycleBody` impl. A bare
///    cyclic bound (`B: Frob<N>`) resolves directly through the natural impl (no E0275), and pins
///    generics the body cannot infer (`N` in `B.frob(n)`).
///  * `wrapped`: the stripped wrapped bounds, for forwarding assertions. They stay out of `local`,
///    so a bound reached through `Deref` need not be provable.
///
/// A cyclic bound more general than the member's impls (`A: Tr<V>` with only
/// `impl<T> Tr<Vec<T>> for A`) is not dropped: the natural impl cannot prove it for every `V`, so
/// it stays in both as a premise (`strip::outruns_headers`).
fn reduce_generics(
    im: &ItemImpl,
    scc: &Scc,
    model: &Model,
) -> (syn::Generics, syn::Generics, Vec<StrippedWrapped>) {
    let (generics, self_ty) = (&im.generics, &*im.self_ty);
    let adt_names: HashSet<String> = model.adts.keys().cloned().collect();
    let member_set = scc.types();
    let mut reduced = generics.clone();
    let mut local = generics.clone();
    let mut wrapped = Vec::new();

    let (mut reduced_preds, mut local_preds) = (Punctuated::new(), Punctuated::new());

    for pred in generics.where_clause.iter().flat_map(|w| &w.predicates) {
        let WherePredicate::Type(pt) = pred else {
            // Lifetime predicates are never cyclic.
            reduced_preds.push(pred.clone());
            local_preds.push(pred.clone());
            continue;
        };
        // Resolve `Self` to the self type, so `where Self: Tr` is handled like `where A: Tr`.
        let mut pt = pt.clone();
        pt.bounded_ty = subst_self(&pt.bounded_ty, self_ty);
        let refs = local_refs(&pt.bounded_ty, &adt_names);
        // A bound `TrB` is cyclic if a referenced type `B` makes `(B, TrB)` part of this SCC. Only
        // cyclic bounds are dropped. Other bounds on the same predicate (`Clone` in
        // `Expr: Eval + Clone`) must stay.
        let mut cyclic_paths: Vec<syn::Path> = Vec::new();
        let mut noncyclic: Punctuated<syn::TypeParamBound, syn::Token![+]> = Punctuated::new();
        for b in &pt.bounds {
            match b {
                syn::TypeParamBound::Trait(tb)
                    if is_stripped_bound(im, &pt.bounded_ty, tb, scc, model, &adt_names) =>
                {
                    cyclic_paths.push(tb.path.clone())
                }
                _ => noncyclic.push(b.clone()),
            }
        }
        if cyclic_paths.is_empty() {
            reduced_preds.push(WherePredicate::Type(pt.clone()));
            local_preds.push(WherePredicate::Type(pt));
            continue;
        }
        let survivor = (!noncyclic.is_empty()).then(|| {
            let mut keep = pt.clone();
            keep.bounds = noncyclic.clone();
            WherePredicate::Type(keep)
        });
        if is_wrapped_member(&pt.bounded_ty, &member_set) {
            // Wrapped: drop from both, and emit a forwarding assertion for each.
            for trait_path in cyclic_paths {
                wrapped.push(StrippedWrapped {
                    container: pt.bounded_ty.clone(),
                    trait_path,
                });
            }
            if let Some(s) = &survivor {
                reduced_preds.push(s.clone());
                local_preds.push(s.clone());
            }
        } else {
            // Bare: drop from `reduced`, but keep the full predicate in `local` to pin generics,
            // with the member's associated types stated on it.
            if let Some(s) = survivor {
                reduced_preds.push(s);
            }
            let kept = with_member_bindings(&pt, &refs, scc, model, &member_set, generics);
            local_preds.push(WherePredicate::Type(kept));
        }
    }

    finish_where(&mut reduced, reduced_preds);
    finish_where(&mut local, local_preds);
    (reduced, local, wrapped)
}

/// The bare predicate kept in `local`, with each cyclic bound stating the associated types of the
/// member's impl (`Stmt<S>: Tr<A>` becomes `Stmt<S>: Tr<A, Error = X>`). A where-clause hides that
/// impl from the body, so without the binding `<Stmt<S> as Tr<A>>::Error` is opaque there. See
/// [`super::member_bindings`] for when a binding is added.
fn with_member_bindings(
    pt: &syn::PredicateType,
    refs: &[String],
    scc: &Scc,
    model: &Model,
    member_set: &HashSet<String>,
    receiving: &syn::Generics,
) -> syn::PredicateType {
    let mut out = pt.clone();
    for b in out.bounds.iter_mut() {
        let syn::TypeParamBound::Trait(tb) = b else {
            continue;
        };
        let (Some(key), Some(seg)) = (trait_key(&tb.path), tb.path.segments.last()) else {
            continue;
        };
        if !refs.iter().any(|r| scc.contains(r, &key)) {
            continue;
        }
        let impls = model
            .impls
            .iter()
            .filter(|ib| ib.trait_key == key)
            .map(|ib| &ib.item);
        let bindings = super::member_bindings::member_bindings(
            &pt.bounded_ty,
            seg,
            impls,
            member_set,
            receiving,
        );
        super::member_bindings::add_bindings(&mut tb.path, bindings);
    }
    out
}

fn finish_where(g: &mut syn::Generics, preds: Punctuated<WherePredicate, syn::Token![,]>) {
    if preds.is_empty() {
        g.where_clause = None;
    } else if let Some(wc) = &mut g.where_clause {
        wc.predicates = preds;
    }
}

/// Is `ty` a container around a member, not the member itself? `Box<Stmt>` is, `Stmt` is not.
/// Only a bare (or `self::`) path is the member, so `crate::other::B<B>` is a container.
fn is_wrapped_member(ty: &Type, members: &HashSet<String>) -> bool {
    !is_member_path(ty, members)
}

pub(crate) fn is_member_path(ty: &Type, members: &HashSet<String>) -> bool {
    match ty {
        Type::Path(tp) if tp.qself.is_none() => {
            bare_ident(&tp.path).is_some_and(|h| members.contains(&h.to_string()))
        }
        _ => false,
    }
}

/// Replace each member path in `ty` with the placeholder, so `Box<Stmt<T>>` becomes
/// `Box<__DecycleElem>` for the forwarding assertion.
fn generalize_members(ty: &Type, members: &HashSet<String>) -> Type {
    fn go(ty: &mut Type, members: &HashSet<String>) {
        if is_member_path(ty, members) {
            let x = memberx_ident();
            *ty = parse_quote!(#x);
            return;
        }
        match ty {
            Type::Path(tp) if tp.qself.is_none() => {
                for seg in tp.path.segments.iter_mut() {
                    if let PathArguments::AngleBracketed(ab) = &mut seg.arguments {
                        for a in ab.args.iter_mut() {
                            if let GenericArgument::Type(t) = a {
                                go(t, members);
                            }
                        }
                    }
                }
            }
            // Collected anew, so a trailing comma (`(A, B,)`) is dropped.
            Type::Tuple(t) => {
                t.elems = std::mem::take(&mut t.elems)
                    .into_iter()
                    .map(|mut e| {
                        go(&mut e, members);
                        e
                    })
                    .collect();
            }
            Type::Reference(r) => go(&mut r.elem, members),
            Type::Ptr(p) => go(&mut p.elem, members),
            Type::Array(a) => go(&mut a.elem, members),
            Type::Slice(s) => go(&mut s.elem, members),
            Type::Paren(p) => go(&mut p.elem, members),
            Type::Group(g) => go(&mut g.elem, members),
            _ => {}
        }
    }
    let mut ty = ty.clone();
    go(&mut ty, members);
    ty
}

/// The forwarding assertion for a stripped `Container<Member>: Trait`. A `const _` block checks
/// `for<__DecycleElem: Trait> Container<__DecycleElem>: Trait`, using two helper fns because an
/// HRTB cannot carry trait bounds. If it fails, the container does not forward the trait.
/// Skipped when the trait or container still mentions an impl generic, which is out of scope there.
///
/// A wrapper inside the container that the module implements may ask its element for more than
/// `Trait`: `Box<Wrap<Stmt>>: Tr` with `impl<T: Tr + Clone> Tr for Wrap<T>` holds only for a
/// `Clone` member. Those bounds go on the element too (`carried_bounds`), so the check asks only
/// whether the container forwards the trait.
///
/// The items are local to the block, so they need no nonce. The helper fn is named as a sentence,
/// so rustc's "required by a bound in ..." note reads as guidance.
fn emit_forwarding_assertion(
    sw: &StrippedWrapped,
    scc: &Scc,
    reduced: &syn::Generics,
    model: &Model,
) -> TokenStream {
    let member_set = scc.types();
    let generalized = generalize_members(&sw.container, &member_set);
    let trait_path = &sw.trait_path;

    let param_idents: HashSet<String> = crate::generics_fmt::type_const_idents(reduced)
        .iter()
        .map(Ident::to_string)
        .collect();
    if path_mentions(trait_path, &param_idents) || type_mentions(&generalized, &param_idents) {
        return quote!();
    }

    let needs = Ident::new(
        "stripped_wrapped_bound_needs_its_container_to_forward_the_trait",
        Span::call_site(),
    );
    let assert = Ident::new("__decycle_check_wrapped_bound_forwards", Span::call_site());
    let u = memberx_ident();
    let x = memberx_ident();
    let carried = carried_bounds(&generalized, trait_path, model);
    quote! {
        const _: () = {
            #[allow(dead_code, non_snake_case)]
            fn #needs<#u: #trait_path>() {}
            #[allow(dead_code, non_snake_case)]
            fn #assert<#x: #trait_path #(+ #carried)*>() {
                #needs::<#generalized>()
            }
        };
    }
}

/// The bounds that the module's impls of wrappers inside `container` put on its element
/// (`__DecycleElem`), other than `trait_path`, for the forwarding assertion.
///
/// Each wrapper around the element is read through the module's impl of `trait_path` for it,
/// with its arguments put in (`premise_flow::wrapper_demands`). A demand on the element is carried.
/// A demand on another type around the element is read the same way. A wrapper with no impl in
/// the module is taken to ask `trait_path` of each argument.
fn carried_bounds(container: &Type, trait_path: &syn::Path, model: &Model) -> Vec<syn::TraitBound> {
    struct Carry<'a> {
        elem: Ident,
        probe: ItemImpl,
        module_impls: Vec<&'a ItemImpl>,
        out: Vec<syn::TraitBound>,
        seen: HashSet<String>,
        /// The types walked already under a trait, by spelling and depth: what they carry is in
        /// `out`. Nested wrappers that each ask several traits of their parts reach the same part
        /// along many ways.
        walked: HashSet<(String, String, usize)>,
    }
    impl Carry<'_> {
        fn walk(&mut self, ty: &Type, tb: &syn::TraitBound, depth: usize) {
            let elem: HashSet<String> = std::iter::once(self.elem.to_string()).collect();
            if depth >= WRAPPER_DEPTH || is_elem(ty, &self.elem) || !type_mentions(ty, &elem) {
                return;
            }
            let walked = (
                ty.to_token_stream().to_string(),
                tb.to_token_stream().to_string(),
                depth,
            );
            if !self.walked.insert(walked) {
                return;
            }
            let pt = syn::PredicateType {
                lifetimes: None,
                bounded_ty: ty.clone(),
                colon_token: Default::default(),
                bounds: std::iter::once(syn::TypeParamBound::Trait(tb.clone())).collect(),
            };
            let demands =
                crate::premise_flow::wrapper_demands(&self.probe, &pt, tb, &self.module_impls);
            let Some(demands) = demands else {
                for part in type_parts(ty) {
                    self.walk(part, tb, depth + 1);
                }
                return;
            };
            for q in demands {
                let Some(syn::TypeParamBound::Trait(qb)) = q.bounds.first() else {
                    continue;
                };
                if q.lifetimes.is_some() {
                    continue;
                }
                if is_elem(&q.bounded_ty, &self.elem) {
                    if self.seen.insert(qb.to_token_stream().to_string()) {
                        self.out.push(qb.clone());
                    }
                } else {
                    self.walk(&q.bounded_ty, qb, depth + 1);
                }
            }
        }
    }
    fn is_elem(ty: &Type, elem: &Ident) -> bool {
        matches!(strip_parens(ty), Type::Path(tp) if tp.qself.is_none() && tp.path.is_ident(elem))
    }
    let elem = memberx_ident();
    let tb: syn::TraitBound = parse_quote!(#trait_path);
    let mut carry = Carry {
        probe: parse_quote!(impl<#elem> #trait_path for #elem {}),
        elem,
        module_impls: model.module_impls.iter().collect(),
        out: Vec::new(),
        seen: std::iter::once(tb.to_token_stream().to_string()).collect(),
        walked: HashSet::new(),
    };
    carry.walk(container, &tb, 0);
    carry.out
}

/// The types directly inside `ty`: a path's type arguments, a tuple's elements, and the element of
/// a reference, pointer, slice or array.
fn type_parts(ty: &Type) -> Vec<&Type> {
    match strip_parens(ty) {
        Type::Path(tp) if tp.qself.is_none() => tp
            .path
            .segments
            .iter()
            .flat_map(|seg| match &seg.arguments {
                PathArguments::AngleBracketed(ab) => ab
                    .args
                    .iter()
                    .filter_map(|a| match a {
                        GenericArgument::Type(t) => Some(t),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            })
            .collect(),
        Type::Tuple(t) => t.elems.iter().collect(),
        Type::Reference(r) => vec![&*r.elem],
        Type::Ptr(p) => vec![&*p.elem],
        Type::Slice(s) => vec![&*s.elem],
        Type::Array(a) => vec![&*a.elem],
        _ => Vec::new(),
    }
}

/// Does `ty` name one of `idents` as the last segment of a path?
fn type_mentions(ty: &Type, idents: &HashSet<String>) -> bool {
    Seek::LastSegment(idents).finds(|f| f.visit_type(ty))
}

/// Does `path` mention any of `idents`? Any segment of `path` counts. Inside its arguments, a path
/// counts by its last segment.
///
/// This includes associated-type bindings. In `Tr<Assoc = X>`, `X` is often an impl generic. If
/// missed, the forwarding assertion would name a parameter that is out of scope (E0412).
fn path_mentions(path: &syn::Path, idents: &HashSet<String>) -> bool {
    path.segments
        .iter()
        .any(|seg| idents.contains(&seg.ident.to_string()))
        || Seek::LastSegment(idents).finds(|f| {
            for seg in &path.segments {
                f.visit_path_arguments(&seg.arguments);
            }
        })
}
