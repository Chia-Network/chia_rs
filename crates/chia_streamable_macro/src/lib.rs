#![allow(clippy::missing_panics_doc)]

use proc_macro::TokenStream;
use proc_macro_crate::{FoundCrate, crate_name};
use proc_macro2::{Ident, Span, TokenStream as TokenStream2};
use quote::quote;
use syn::punctuated::Punctuated;
use syn::token::Pub;
use syn::{
    Data, DeriveInput, Expr, Fields, FieldsNamed, FieldsUnnamed, Index, Lit, Type, Visibility,
    parse_macro_input,
};

/// Derives `Streamable` for a struct, makes its fields public, and adds a `new`
/// constructor. The following flags can be combined with commas.
///
/// - `message` implements `ChiaProtocolMessage` using the struct name as the
///   message type and skips the serde derives inside `chia-protocol`.
/// - `no_streamable` skips the `Streamable` derive.
///
/// The remaining flags only take effect inside `chia-protocol`.
///
/// - `subclass` allows Python subclasses when `py-bindings` is enabled.
/// - `no_serde` skips the `Serialize` and `Deserialize` derives for `serde`.
/// - `no_json` skips the `PyJsonDict` derive for `py-bindings`.
/// - `no_arbitrary` skips the `Arbitrary` derive for `arbitrary`, allowing a
///   manual implementation when fields must satisfy joint constraints.
#[proc_macro_attribute]
pub fn streamable(attr: TokenStream, item: TokenStream) -> TokenStream {
    let found_crate =
        crate_name("chia-protocol").expect("chia-protocol is present in `Cargo.toml`");

    let chia_protocol = match &found_crate {
        FoundCrate::Itself => quote!(crate),
        FoundCrate::Name(name) => {
            let ident = Ident::new(name, Span::call_site());
            quote!(#ident)
        }
    };

    let flags = parse_macro_input!(attr with Punctuated::<Ident, syn::Token![,]>::parse_terminated);
    let mut is_message = false;
    let mut is_subclass = false;
    let mut no_serde = false;
    let mut no_json = false;
    let mut no_streamable = false;
    let mut no_arbitrary = false;
    for flag in flags {
        match flag.to_string().as_str() {
            "message" => is_message = true,
            "subclass" => is_subclass = true,
            "no_serde" => no_serde = true,
            "no_json" => no_json = true,
            "no_streamable" => no_streamable = true,
            "no_arbitrary" => no_arbitrary = true,
            _ => {
                return syn::Error::new_spanned(flag, "unknown streamable option")
                    .into_compile_error()
                    .into();
            }
        }
    }

    let mut input: DeriveInput = parse_macro_input!(item);
    let name = input.ident.clone();
    let name_ref = &name;

    let mut extra_impls = Vec::new();

    if let Data::Struct(data) = &mut input.data {
        let mut field_names = Vec::new();
        let mut field_types = Vec::new();

        for (i, field) in data.fields.iter_mut().enumerate() {
            field.vis = Visibility::Public(Pub::default());
            field_names.push(Ident::new(
                &field
                    .ident
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or(format!("field_{i}")),
                Span::mixed_site(),
            ));
            field_types.push(field.ty.clone());
        }

        let init_names = field_names.clone();

        let initializer = match &data.fields {
            Fields::Named(..) => quote!( Self { #( #init_names ),* } ),
            Fields::Unnamed(..) => quote!( Self( #( #init_names ),* ) ),
            Fields::Unit => quote!(Self),
        };

        if field_names.is_empty() {
            extra_impls.push(quote! {
                impl Default for #name_ref {
                    fn default() -> Self {
                        Self::new()
                    }
                }
            });
        }

        extra_impls.push(quote! {
            impl #name_ref {
                #[allow(clippy::too_many_arguments)]
                pub fn new( #( #field_names: #field_types ),* ) -> #name_ref {
                    #initializer
                }
            }
        });

        if is_message {
            extra_impls.push(quote! {
                impl #chia_protocol::ChiaProtocolMessage for #name_ref {
                    fn msg_type() -> #chia_protocol::ProtocolMessageTypes {
                        #chia_protocol::ProtocolMessageTypes::#name_ref
                    }
                }
            });
        }
    } else {
        panic!("only structs are supported");
    }

    let main_derives = if no_streamable {
        quote! {
            #[derive(Hash, Debug, Clone, Eq, PartialEq)]
        }
    } else {
        quote! {
            #[derive(chia_streamable_macro::Streamable, Hash, Debug, Clone, Eq, PartialEq)]
        }
    };

    let class_attrs = if is_subclass {
        quote!(subclass)
    } else {
        quote!()
    };

    // If you're calling the macro from `chia-protocol`, enable Python bindings and arbitrary conditionally.
    // Otherwise, you're calling it from an external crate which doesn't have this infrastructure setup.
    // In that case, the caller can add these macros manually if they want to.
    let attrs = if matches!(found_crate, FoundCrate::Itself) {
        let serde = if is_message || no_serde {
            TokenStream2::default()
        } else {
            quote! {
                #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
            }
        };

        let json_dict = if no_json {
            TokenStream2::default()
        } else {
            quote! {
                #[cfg_attr(feature = "py-bindings", derive(chia_py_streamable_macro::PyJsonDict))]
            }
        };

        let arbitrary = if no_arbitrary {
            TokenStream2::default()
        } else {
            quote!(#[cfg_attr(feature = "arbitrary", derive(arbitrary::Arbitrary))])
        };

        quote! {
            #[cfg_attr(
                feature = "py-bindings", pyo3::pyclass(from_py_object, #class_attrs), derive(
                    chia_py_streamable_macro::PyStreamable,
                    chia_py_streamable_macro::PyGetters
                )
            )]
            #json_dict
            #main_derives
            #arbitrary
            #serde
        }
    } else {
        main_derives
    };

    quote! {
        #attrs
        #input
        #( #extra_impls )*
    }
    .into()
}

/// A `#[witness]` type contributes no bytes to the protocol digest. On a
/// struct field, the marker skips that whole field (including container
/// prefixes). Both are still serialized and parsed normally. Unmarked fields
/// contribute their own digest and propagate their type's `MAY_HAVE_WITNESS`.
#[proc_macro_derive(Streamable, attributes(witness))]
pub fn chia_streamable_macro(input: TokenStream) -> TokenStream {
    let found_crate = crate_name("chia-traits").expect("chia-traits is present in `Cargo.toml`");

    let crate_name = match found_crate {
        FoundCrate::Itself => quote!(crate),
        FoundCrate::Name(name) => {
            let ident = Ident::new(&name, Span::call_site());
            quote!(#ident)
        }
    };

    let input = parse_macro_input!(input);
    derive_streamable(&crate_name, input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

fn witness_marker(attrs: &[syn::Attribute]) -> syn::Result<bool> {
    if let Some(attr) = attrs.iter().find(|attr| attr.path().is_ident("witness")) {
        attr.meta.require_path_only()?;
        Ok(true)
    } else {
        Ok(false)
    }
}

fn derive_streamable(crate_name: &TokenStream2, input: DeriveInput) -> syn::Result<TokenStream2> {
    let DeriveInput {
        ident, data, attrs, ..
    } = input;
    let type_witness = witness_marker(&attrs)?;
    let mut marked = type_witness;
    let mut digest_members = Vec::new();

    let mut fnames = Vec::<Ident>::new();
    let mut findices = Vec::<Index>::new();
    let mut ftypes = Vec::<Type>::new();
    match data {
        Data::Enum(e) => {
            let mut names = Vec::<Ident>::new();
            let mut values = Vec::<u8>::new();
            for v in &e.variants {
                if witness_marker(&v.attrs)? {
                    return Err(syn::Error::new_spanned(
                        v,
                        "mark the enum type or a struct field with #[witness]",
                    ));
                }
                names.push(v.ident.clone());
                let Some((_, expr)) = &v.discriminant else {
                    panic!("unsupported enum");
                };
                let Expr::Lit(l) = expr else {
                    panic!("unsupported enum (no literal)");
                };
                let Lit::Int(i) = &l.lit else {
                    panic!("unsupported enum (literal is not integer)");
                };
                values.push(
                    i.base10_parse::<u8>()
                        .expect("unsupported enum (value not u8)"),
                );
            }
            let ret = quote! {
                impl #crate_name::Streamable for #ident {
                    const MAY_HAVE_WITNESS: bool = #type_witness;

                    fn update_digest(&self, digest: &mut chia_sha2::Sha256) {
                        if !#type_witness {
                            <u8 as #crate_name::Streamable>::update_digest(&(*self as u8), digest);
                        }
                    }
                    fn stream(&self, out: &mut Vec<u8>) -> #crate_name::chia_error::Result<()> {
                        <u8 as #crate_name::Streamable>::stream(&(*self as u8), out)
                    }
                    fn parse<const TRUSTED: bool>(input: &mut std::io::Cursor<&[u8]>) -> #crate_name::chia_error::Result<Self> {
                        let v = <u8 as #crate_name::Streamable>::parse::<TRUSTED>(input)?;
                        match &v {
                            #(#values => Ok(Self::#names),)*
                            _ => Err(#crate_name::chia_error::Error::InvalidEnum),
                        }
                    }
                }
            };
            return Ok(ret);
        }
        Data::Union(_) => {
            panic!("Streamable does not support Unions");
        }
        Data::Struct(s) => {
            for (member, field) in s.fields.members().zip(&s.fields) {
                if witness_marker(&field.attrs)? {
                    marked = true;
                } else if !type_witness {
                    digest_members.push(member);
                }
            }
            match s.fields {
                Fields::Unnamed(FieldsUnnamed { unnamed, .. }) => {
                    for (index, f) in unnamed.iter().enumerate() {
                        findices.push(Index::from(index));
                        ftypes.push(f.ty.clone());
                    }
                }
                Fields::Unit => {}
                Fields::Named(FieldsNamed { named, .. }) => {
                    for f in &named {
                        fnames.push(f.ident.as_ref().unwrap().clone());
                        ftypes.push(f.ty.clone());
                    }
                }
            }
        }
    }

    let digest_impl = quote! {
        const MAY_HAVE_WITNESS: bool = #marked #( || <#ftypes as #crate_name::Streamable>::MAY_HAVE_WITNESS )*;
        fn update_digest(&self, digest: &mut chia_sha2::Sha256) {
            #(self.#digest_members.update_digest(digest);)*
        }
    };
    if !fnames.is_empty() {
        let ret = quote! {
            impl #crate_name::Streamable for #ident {
                #digest_impl
                fn stream(&self, out: &mut Vec<u8>) -> #crate_name::chia_error::Result<()> {
                    #(self.#fnames.stream(out)?;)*
                    Ok(())
                }
                fn parse<const TRUSTED: bool>(input: &mut std::io::Cursor<&[u8]>) -> #crate_name::chia_error::Result<Self> {
                    Ok(Self { #( #fnames: <#ftypes as #crate_name::Streamable>::parse::<TRUSTED>(input)?, )* })
                }
            }
        };
        Ok(ret)
    } else if !findices.is_empty() {
        let ret = quote! {
            impl #crate_name::Streamable for #ident {
                #digest_impl
                fn stream(&self, out: &mut Vec<u8>) -> #crate_name::chia_error::Result<()> {
                    #(self.#findices.stream(out)?;)*
                    Ok(())
                }
                fn parse<const TRUSTED: bool>(input: &mut std::io::Cursor<&[u8]>) -> #crate_name::chia_error::Result<Self> {
                    Ok(Self( #( <#ftypes as #crate_name::Streamable>::parse::<TRUSTED>(input)?, )* ))
                }
            }
        };
        Ok(ret)
    } else {
        // this is an empty type (Unit)
        let ret = quote! {
            impl #crate_name::Streamable for #ident {
                #digest_impl
                fn stream(&self, _out: &mut Vec<u8>) -> #crate_name::chia_error::Result<()> {
                    Ok(())
                }
                fn parse<const TRUSTED: bool>(_input: &mut std::io::Cursor<&[u8]>) -> #crate_name::chia_error::Result<Self> {
                    Ok(Self{})
                }
            }
        };
        Ok(ret)
    }
}
