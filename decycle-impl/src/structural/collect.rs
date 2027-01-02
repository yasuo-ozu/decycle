//! Collection: read the module body into a `Model` of local ADTs and their trait impls.

use super::*;
use std::cell::RefCell;

/// A local algebraic data type (struct or enum) defined in the module.
pub(crate) struct Adt {
    pub ident: Ident,
    pub generics: syn::Generics,
    /// The terminator copies this, so a private type gets a private terminator and no
    /// `private_interfaces` warning.
    pub vis: syn::Visibility,
    /// Its `#[cfg]`s are copied onto the generated terminator and impls.
    pub attrs: Vec<syn::Attribute>,
}

/// One `impl Trait for Type { .. }` block in the module.
pub(crate) struct ImplBlock {
    pub trait_key: String,
    pub self_ident: Ident,
    /// The generic args on the self type (`Statement<Span>` → `[Span]`).
    pub self_args: Vec<GenericArgument>,
    pub item: ItemImpl,
}

pub(crate) struct Model {
    pub adts: BTreeMap<String, Adt>,
    pub impls: Vec<ImplBlock>,
    /// Traits declared in this module, keyed like an impl (`impl_trait_key`).
    ///
    /// An impl may spell a `Self` position with the concrete self type. The terminator impl is of
    /// the same trait for another self type, so those positions must be re-spelled `Self`
    /// (`canonicalize_method_sig`). Only the declaration tells which positions are `Self`; a
    /// declared concrete `&A` parameter must stay as it is.
    pub traits: BTreeMap<String, syn::ItemTrait>,
    /// Every trait impl in the module, in order, as `Model::collect` saw it. Unlike `impls`, this
    /// includes impls for a type with no local head, such as a tuple or an imported wrapper. A
    /// bound on a wrapper is read through the module's impl of it.
    pub module_impls: Vec<ItemImpl>,
    /// The names the module's `use` items bind, but a glob's. Each maps to the name it imports
    /// when the path starts at `std`, `core` or `alloc` (`use core::fmt::Debug as D` maps `D` to
    /// `Debug`), and to `None` otherwise. A bound names a standard trait only if no import binds
    /// the name to something else (`TraitReach`).
    pub imports: HashMap<String, Option<String>>,
    /// `Model::all_wrapper_demands`'s answers.
    demands: RefCell<HashMap<[String; 4], Option<Vec<syn::PredicateType>>>>,
    pub nonce: u64,
}

impl Model {
    pub fn trait_method_sig(&self, trait_key: &str, name: &Ident) -> Option<&syn::Signature> {
        crate::names::trait_fns(self.traits.get(trait_key)?)
            .map(|f| &f.sig)
            .find(|sig| sig.ident == *name)
    }

    /// Is this trait declared in the module (as opposed to `#[decycle] use`-imported)?
    pub fn has_trait_decl(&self, trait_key: &str) -> bool {
        self.traits.contains_key(trait_key)
    }

    pub fn collect(items: &[Item], nonce: u64) -> syn::Result<Self> {
        let mut adts = BTreeMap::new();
        let mut impls = Vec::new();
        let mut traits = BTreeMap::new();
        let mut module_impls = Vec::new();
        let mut imports = HashMap::new();
        for it in items {
            match it {
                Item::Use(u) => collect_imports(&u.tree, None, &mut imports),
                Item::Struct(ItemStruct {
                    attrs,
                    vis,
                    ident,
                    generics,
                    ..
                })
                | Item::Enum(ItemEnum {
                    attrs,
                    vis,
                    ident,
                    generics,
                    ..
                }) => {
                    adts.insert(
                        ident.to_string(),
                        Adt {
                            ident: ident.clone(),
                            generics: generics.clone(),
                            vis: vis.clone(),
                            attrs: attrs.clone(),
                        },
                    );
                }
                Item::Trait(t) => {
                    traits.insert(t.ident.to_string(), t.clone());
                }
                Item::Impl(im) if im.trait_.is_some() => {
                    module_impls.push(im.clone());
                    if let (Some(key), Some(self_id)) = (impl_trait_key(im), impl_self_ident(im)) {
                        impls.push(ImplBlock {
                            trait_key: key,
                            self_ident: self_id,
                            self_args: impl_self_args(im),
                            item: im.clone(),
                        });
                    }
                }
                _ => {}
            }
        }
        Ok(Model {
            adts,
            impls,
            traits,
            module_impls,
            imports,
            demands: RefCell::new(HashMap::new()),
            nonce,
        })
    }

    /// `premise_flow::all_wrapper_demands` against `module_impls`, remembered. The answer depends
    /// on `receiver` only through its parameters, so impls with the same parameters share it:
    /// the members of one cycle read the same wrappers again and again.
    pub(crate) fn all_wrapper_demands(
        &self,
        receiver: &ItemImpl,
        pt: &syn::PredicateType,
        tb: &syn::TraitBound,
    ) -> Option<Vec<syn::PredicateType>> {
        let key = [
            receiver.generics.params.to_token_stream().to_string(),
            pt.lifetimes.to_token_stream().to_string(),
            pt.bounded_ty.to_token_stream().to_string(),
            tb.to_token_stream().to_string(),
        ];
        if let Some(known) = self.demands.borrow().get(&key) {
            return known.clone();
        }
        let impls: Vec<&ItemImpl> = self.module_impls.iter().collect();
        let answer = crate::premise_flow::all_wrapper_demands(receiver, pt, tb, &impls);
        self.demands.borrow_mut().insert(key, answer.clone());
        answer
    }
}

/// Add the names `tree` binds to `imports` (see `Model::imports`). `root` is the first segment of
/// the path so far.
fn collect_imports(
    tree: &syn::UseTree,
    root: Option<&Ident>,
    imports: &mut HashMap<String, Option<String>>,
) {
    let from_std = |root: Option<&Ident>, original: &Ident| {
        root.filter(|r| *r == "std" || *r == "core" || *r == "alloc")
            .map(|_| original.to_string())
    };
    match tree {
        syn::UseTree::Path(p) => collect_imports(&p.tree, root.or(Some(&p.ident)), imports),
        syn::UseTree::Name(n) => {
            imports.insert(n.ident.to_string(), from_std(root, &n.ident));
        }
        syn::UseTree::Rename(r) => {
            imports.insert(r.rename.to_string(), from_std(root, &r.ident));
        }
        syn::UseTree::Group(g) => {
            for t in &g.items {
                collect_imports(t, root, imports);
            }
        }
        syn::UseTree::Glob(_) => {}
    }
}

/// The trait's ident, used as the key. Only a one-segment path (after an optional `self::`) has
/// one. A qualified path (`crate::m::Tr`, `super::Tr`) is the opt-out: the impl takes no part in
/// the cycle and is re-emitted as written.
pub(crate) fn impl_trait_key(im: &ItemImpl) -> Option<String> {
    let (_, path, _) = im.trait_.as_ref()?;
    trait_key(path)
}

/// The key of a bound's trait. A qualified path is the opt-out, so it forms no edge.
pub(crate) fn trait_key(path: &syn::Path) -> Option<String> {
    bare_ident(path).map(|ident| ident.to_string())
}

/// The self type's ident, which keys the impl as a cycle member. Only a bare (or `self::`) path
/// has one. `impl Tr for crate::other::B` is the opt-out, even beside a local `B`.
pub(crate) fn impl_self_ident(im: &ItemImpl) -> Option<Ident> {
    crate::names::local_type_head_ident(&im.self_ty)
}

fn impl_self_args(im: &ItemImpl) -> Vec<GenericArgument> {
    if let Type::Path(tp) = &*im.self_ty {
        if let Some(seg) = tp.path.segments.last() {
            if let PathArguments::AngleBracketed(ab) = &seg.arguments {
                return ab.args.iter().cloned().collect();
            }
        }
    }
    vec![]
}
