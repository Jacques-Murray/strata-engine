//! Derive macros for `strata_ecs`. Use them through the re-export, `strata_ecs::Reflect`.

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{format_ident, quote};
use syn::{
    Data, DeriveInput, Error, Fields, Ident, Index, Result, parse_macro_input, parse_quote,
    spanned::Spanned,
};

/// Derives `strata_ecs::Reflect`.
///
/// - Structs with named fields become a `Value::Map` of their fields in declaration order.
/// - Tuple structs become a `Value::Seq`, except newtypes (one reflected field), which are
///   reflected as that field alone. Unit structs become an empty map.
/// - Enum unit variants become `Value::Str(variant name)`; variants with fields become a
///   one-entry map from the variant name to the fields (laid out like a struct).
///
/// `#[reflect(skip)]` on a field leaves it out of the value; rebuilding fills it with
/// `Default::default()`. Every type parameter gets a `Reflect` bound.
#[proc_macro_derive(Reflect, attributes(reflect))]
pub fn derive_reflect(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    expand(&input)
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

fn expand(input: &DeriveInput) -> Result<TokenStream2> {
    let name = &input.ident;
    let mut generics = input.generics.clone();
    for param in generics.type_params_mut() {
        param.bounds.push(parse_quote!(::strata_ecs::Reflect));
    }
    let (impl_generics, ty_generics, where_clause) = generics.split_for_impl();

    let (to_value, from_value) = match &input.data {
        Data::Struct(data) => {
            let fields = FieldList::parse(&data.fields)?;
            (
                fields.struct_to_value(),
                fields.build_expr(&quote!(Self), &quote!(__value)),
            )
        }
        Data::Enum(data) => enum_bodies(data)?,
        Data::Union(_) => {
            return Err(Error::new(
                Span::call_site(),
                "Reflect cannot be derived for unions",
            ));
        }
    };

    Ok(quote! {
        #[automatically_derived]
        #[allow(clippy::redundant_closure_call)]
        impl #impl_generics ::strata_ecs::Reflect for #name #ty_generics #where_clause {
            fn to_value(&self) -> ::strata_ecs::Value {
                #to_value
            }

            fn from_value(
                __value: &::strata_ecs::Value,
            ) -> ::core::result::Result<Self, ::strata_ecs::ReflectError> {
                #from_value
            }
        }
    })
}

/// The kind of a field list.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Named,
    Tuple,
    Unit,
}

struct Field {
    /// The field's name, or its position for tuple fields.
    member: syn::Member,
    /// A local binding for the field, used when destructuring enum variants.
    binding: Ident,
    skip: bool,
}

struct FieldList {
    shape: Shape,
    fields: Vec<Field>,
}

impl FieldList {
    fn parse(fields: &Fields) -> Result<Self> {
        let shape = match fields {
            Fields::Named(_) => Shape::Named,
            Fields::Unnamed(_) => Shape::Tuple,
            Fields::Unit => Shape::Unit,
        };
        let fields = fields
            .iter()
            .enumerate()
            .map(|(i, field)| {
                let (member, binding) = match &field.ident {
                    Some(ident) => (
                        syn::Member::Named(ident.clone()),
                        format_ident!("__f_{ident}"),
                    ),
                    None => (
                        syn::Member::Unnamed(Index {
                            index: u32::try_from(i).unwrap_or(u32::MAX),
                            span: field.span(),
                        }),
                        format_ident!("__f{i}"),
                    ),
                };
                Ok(Field {
                    member,
                    binding,
                    skip: has_skip(&field.attrs)?,
                })
            })
            .collect::<Result<_>>()?;
        Ok(Self { shape, fields })
    }

    /// A tuple with exactly one reflected field, which is reflected as that field alone.
    fn is_newtype(&self) -> bool {
        self.shape == Shape::Tuple && self.fields.iter().filter(|f| !f.skip).count() == 1
    }

    /// The value of the listed fields, given an expression for each field.
    fn value_of(&self, access: impl Fn(&Field) -> TokenStream2) -> TokenStream2 {
        let kept = self.fields.iter().filter(|f| !f.skip);
        match self.shape {
            Shape::Named => {
                let entries = kept.map(|f| {
                    let key = member_name(&f.member);
                    let expr = access(f);
                    quote! {
                        (::std::string::String::from(#key), ::strata_ecs::Reflect::to_value(#expr))
                    }
                });
                quote!(::strata_ecs::Value::Map(::std::vec![#(#entries),*]))
            }
            Shape::Tuple => {
                let mut items = kept.map(|f| {
                    let expr = access(f);
                    quote!(::strata_ecs::Reflect::to_value(#expr))
                });
                if self.is_newtype() {
                    items.next().unwrap_or_default()
                } else {
                    quote!(::strata_ecs::Value::Seq(::std::vec![#(#items),*]))
                }
            }
            Shape::Unit => quote!(::strata_ecs::Value::Map(::std::vec::Vec::new())),
        }
    }

    fn struct_to_value(&self) -> TokenStream2 {
        self.value_of(|f| {
            let member = &f.member;
            quote!(&self.#member)
        })
    }

    /// The pattern that binds every field of a variant (`{ a: __f_a, .. }` or `(__f0, ..)`).
    fn pattern(&self) -> TokenStream2 {
        match self.shape {
            Shape::Named => {
                let parts = self.fields.iter().map(|f| {
                    let member = &f.member;
                    let binding = &f.binding;
                    if f.skip {
                        quote!(#member: _)
                    } else {
                        quote!(#member: #binding)
                    }
                });
                quote!({ #(#parts),* })
            }
            Shape::Tuple => {
                let parts = self.fields.iter().map(|f| {
                    let binding = &f.binding;
                    if f.skip { quote!(_) } else { quote!(#binding) }
                });
                quote!((#(#parts),*))
            }
            Shape::Unit => quote!(),
        }
    }

    /// An expression building `path` (a struct or variant) from the value `source`.
    fn build_expr(&self, path: &TokenStream2, source: &TokenStream2) -> TokenStream2 {
        let mut position = 0usize;
        let inits: Vec<_> = self
            .fields
            .iter()
            .map(|f| {
                let member = &f.member;
                let expr = if f.skip {
                    quote!(::core::default::Default::default())
                } else if self.shape == Shape::Named {
                    let key = member_name(member);
                    quote!(::strata_ecs::field(#source, #key)?)
                } else if self.is_newtype() {
                    quote!(::strata_ecs::Reflect::from_value(#source)?)
                } else {
                    let i = position;
                    position += 1;
                    quote!(::strata_ecs::element(#source, #i)?)
                };
                quote!(#member: #expr)
            })
            .collect();
        if self.shape == Shape::Unit {
            quote! {{
                #source.as_map()?;
                ::core::result::Result::Ok(#path)
            }}
        } else {
            quote!(::core::result::Result::Ok(#path { #(#inits),* }))
        }
    }
}

fn enum_bodies(data: &syn::DataEnum) -> Result<(TokenStream2, TokenStream2)> {
    let mut to_arms = Vec::new();
    let mut unit_arms = Vec::new();
    let mut data_arms = Vec::new();

    for variant in &data.variants {
        if variant.attrs.iter().any(|a| a.path().is_ident("reflect")) {
            return Err(Error::new(
                variant.span(),
                "#[reflect(...)] is only supported on fields",
            ));
        }
        let ident = &variant.ident;
        let key = ident.to_string();
        let fields = FieldList::parse(&variant.fields)?;
        if fields.shape == Shape::Unit {
            to_arms.push(quote! {
                Self::#ident => ::strata_ecs::Value::Str(::std::string::String::from(#key))
            });
            unit_arms.push(quote!(#key => ::core::result::Result::Ok(Self::#ident)));
        } else {
            let pattern = fields.pattern();
            let inner = fields.value_of(|f| {
                let binding = &f.binding;
                quote!(#binding)
            });
            to_arms.push(quote! {
                Self::#ident #pattern => ::strata_ecs::Value::Map(::std::vec![(
                    ::std::string::String::from(#key),
                    #inner,
                )])
            });
            let build = fields.build_expr(&quote!(Self::#ident), &quote!(__inner));
            data_arms.push(quote! {
                #key => (|| -> ::core::result::Result<Self, ::strata_ecs::ReflectError> { #build })()
                    .map_err(|e| e.in_field(#key))
            });
        }
    }

    let to_value = if to_arms.is_empty() {
        quote!(match *self {})
    } else {
        quote!(match self { #(#to_arms),* })
    };
    let from_value = quote! {
        match __value {
            ::strata_ecs::Value::Str(__name) => match __name.as_str() {
                #(#unit_arms,)*
                __other => ::core::result::Result::Err(
                    ::strata_ecs::ReflectError::unknown_variant(__other),
                ),
            },
            ::strata_ecs::Value::Map(__entries) if __entries.len() == 1 => {
                let (__name, __inner) = &__entries[0];
                match __name.as_str() {
                    #(#data_arms,)*
                    __other => ::core::result::Result::Err(
                        ::strata_ecs::ReflectError::unknown_variant(__other),
                    ),
                }
            }
            __other => ::core::result::Result::Err(
                ::strata_ecs::ReflectError::expected("enum variant", __other),
            ),
        }
    };
    Ok((to_value, from_value))
}

fn member_name(member: &syn::Member) -> String {
    match member {
        syn::Member::Named(ident) => ident.to_string(),
        syn::Member::Unnamed(index) => index.index.to_string(),
    }
}

/// Whether the attributes contain `#[reflect(skip)]`; any other `reflect` option is an error.
fn has_skip(attrs: &[syn::Attribute]) -> Result<bool> {
    let mut skip = false;
    for attr in attrs.iter().filter(|a| a.path().is_ident("reflect")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("skip") {
                skip = true;
                Ok(())
            } else {
                Err(meta.error("unknown reflect option; expected `skip`"))
            }
        })?;
    }
    Ok(skip)
}
