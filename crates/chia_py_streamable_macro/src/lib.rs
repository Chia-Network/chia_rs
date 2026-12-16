#![allow(clippy::missing_panics_doc)]

use proc_macro_crate::{FoundCrate, crate_name};
use proc_macro2::{Ident, Span};
use quote::quote;
use syn::{DeriveInput, FieldsNamed, FieldsUnnamed, parse_macro_input};

fn maybe_upper_fields(py_uppercase: bool, fnames: Vec<Ident>) -> Vec<Ident> {
    if py_uppercase {
        fnames
            .into_iter()
            .map(|f| Ident::new(&f.to_string().to_uppercase(), Span::call_site()))
            .collect()
    } else {
        fnames
    }
}

fn is_vec_type(ty: &syn::Type) -> bool {
    if let syn::Type::Path(type_path) = ty {
        if let Some(segment) = type_path.path.segments.last() {
            return segment.ident == "Vec";
        }
    }
    false
}

// Returns T for a field of type Option<Box<T>>.
fn option_box_payload_type(ty: &syn::Type) -> Option<&syn::Type> {
    fn type_argument<'a>(ty: &'a syn::Type, name: &str) -> Option<&'a syn::Type> {
        let syn::Type::Path(path) = ty else {
            return None;
        };
        let segment = path.path.segments.last()?;
        if segment.ident != name {
            return None;
        }
        let syn::PathArguments::AngleBracketed(args) = &segment.arguments else {
            return None;
        };
        let syn::GenericArgument::Type(inner) = args.args.first()? else {
            return None;
        };
        Some(inner)
    }
    type_argument(type_argument(ty, "Option")?, "Box")
}

#[proc_macro_derive(PyStreamable, attributes(py_uppercase, py_pickle))]
pub fn py_streamable_macro(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let found_crate = crate_name("chia-traits").expect("chia-traits is present in `Cargo.toml`");

    let crate_name = match found_crate {
        FoundCrate::Itself => quote!(crate),
        FoundCrate::Name(name) => {
            let ident = Ident::new(&name, Span::call_site());
            quote!(#ident)
        }
    };

    let DeriveInput {
        ident, data, attrs, ..
    } = parse_macro_input!(input);

    let mut py_uppercase = false;
    let mut py_pickle = false;
    for attr in &attrs {
        if attr.path().is_ident("py_uppercase") {
            py_uppercase = true;
        } else if attr.path().is_ident("py_pickle") {
            py_pickle = true;
        }
    }

    let fields = match data {
        syn::Data::Struct(s) => s.fields,
        syn::Data::Enum(_) => {
            return quote! {
                impl<'a, 'py> pyo3::conversion::FromPyObject<'a, 'py> for #ident {
                    type Error = pyo3::PyErr;

                    fn extract(obj: pyo3::Borrowed<'a, 'py, pyo3::PyAny>) -> pyo3::PyResult<Self> {
                        use pyo3::types::PyAnyMethods;
                        let v: u8 = obj.extract()?;
                        <Self as #crate_name::Streamable>::parse::<false>(&mut std::io::Cursor::<&[u8]>::new(&[v])).map_err(|e| e.into())
                    }
                }

                impl<'py> pyo3::conversion::IntoPyObject<'py> for #ident {
                    type Target = pyo3::PyAny;
                    type Output = pyo3::Bound<'py, Self::Target>;
                    type Error = std::convert::Infallible;

                    fn into_pyobject(self, py: pyo3::Python<'py>) -> ::core::result::Result<Self::Output, Self::Error> {
                        Ok(pyo3::IntoPyObject::into_pyobject(self as u8, py)?
                            .clone()
                            .into_any())
                    }
                }
            }
            .into();
        }
        syn::Data::Union(_) => {
            panic!("Streamable only support struct");
        }
    };

    let mut py_protocol = quote! {
        #[pyo3::pymethods]
        impl #ident {
            fn __richcmp__(&self, other: pyo3::PyRef<Self>, op: pyo3::class::basic::CompareOp) -> pyo3::PyResult<pyo3::Py<pyo3::PyAny>> {
                use pyo3::class::basic::CompareOp;
                use pyo3::IntoPyObjectExt;
                let py = other.py();
                match op {
                    CompareOp::Eq => (self == &*other).into_py_any(py),
                    CompareOp::Ne => (self != &*other).into_py_any(py),
                    _ => Ok(py.NotImplemented()),
                }
            }

            fn __hash__(&self) -> pyo3::PyResult<isize> {
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                std::hash::Hash::hash(self, &mut hasher);
                Ok(std::hash::Hasher::finish(&hasher) as isize)
            }
        }

        impl #crate_name::ChiaToPython for #ident {
            fn to_python<'a>(&self, py: pyo3::Python<'a>) -> pyo3::PyResult<pyo3::Bound<'a, pyo3::PyAny>> {
                Ok(pyo3::Py::new(py, self.clone())?.into_bound(py).into_any())
            }
        }
    };

    let mut fnames = Vec::<Ident>::new();
    let mut ftypes = Vec::<syn::Type>::new();

    match fields {
        syn::Fields::Named(FieldsNamed { named, .. }) => {
            for f in &named {
                fnames.push(f.ident.as_ref().unwrap().clone());
                ftypes.push(f.ty.clone());
            }

            let fnames_maybe_upper = maybe_upper_fields(py_uppercase, fnames.clone());

            // Python constructor argument types: Option<Box<T>> fields accept Option<T>.
            let py_types: Vec<_> = ftypes
                .iter()
                .map(|ty| {
                    if let Some(inner) = option_box_payload_type(ty) {
                        quote!(Option<#inner>)
                    } else {
                        quote!(#ty)
                    }
                })
                .collect();
            // Rust field initializer expressions: the argument name, or name.map(Box::new)
            // when a Python-facing Option<T> initializes an Option<Box<T>> field.
            let py_values: Vec<_> = ftypes
                .iter()
                .zip(&fnames_maybe_upper)
                .map(|(ty, name)| {
                    if option_box_payload_type(ty).is_some() {
                        quote!(#name.map(Box::new))
                    } else {
                        quote!(#name)
                    }
                })
                .collect();
            // Expressions used by replace() to extract Python values and box optional payloads.
            let extracts: Vec<_> = ftypes
                .iter()
                .map(|ty| {
                    if let Some(inner) = option_box_payload_type(ty) {
                        quote!(value.extract::<Option<#inner>>()?.map(Box::new))
                    } else {
                        quote!(value.extract()?)
                    }
                })
                .collect();

            py_protocol.extend(quote! {
                #[pyo3::pymethods]
                impl #ident {
                    #[allow(too_many_arguments)]
                    #[new]
                    #[pyo3(signature = (#(#fnames_maybe_upper),*))]
                    pub fn py_new ( #(#fnames_maybe_upper : #py_types),* ) -> Self {
                        Self { #(#fnames: #py_values),* }
                    }
                }
            });

            if py_uppercase {
                py_protocol.extend(quote! {
                    #[pyo3::pymethods]
                    impl #ident {
                        fn __repr__(&self) -> pyo3::PyResult<String> {
                            Ok(format!(concat!(stringify!(#ident), " {{ ", #(stringify!(#fnames_maybe_upper), ": {:?}, ",)* "}}"), #(self.#fnames,)*))
                        }
                    }
                });
            } else {
                py_protocol.extend(quote! {
                    #[pyo3::pymethods]
                    impl #ident {
                        fn __repr__(&self) -> pyo3::PyResult<String> {
                            Ok(format!("{self:?}"))
                        }
                    }
                });
            }

            if !named.is_empty() {
                py_protocol.extend(quote! {
                    #[pyo3::pymethods]
                    impl #ident {
                        #[pyo3(signature = (**kwargs))]
                        fn replace(&self, kwargs: Option<&pyo3::Bound<pyo3::types::PyDict>>) -> pyo3::PyResult<Self> {
                            let mut ret = self.clone();
                            if let Some(kwargs) = kwargs {
                                use pyo3::prelude::PyDictMethods;
                                let iter = kwargs.iter();
                                for (field, value) in iter {
                                    use pyo3::prelude::PyAnyMethods;
                                    let field = field.extract::<String>()?;
                                    match field.as_str() {
                                        #(stringify!(#fnames_maybe_upper) => {
                                            ret.#fnames = #extracts;
                                        }),*
                                        _ => { return Err(pyo3::exceptions::PyKeyError::new_err(format!("unknown field {field}"))); }
                                    }
                                }
                            }
                            Ok(ret)
                        }
                    }
                });
            }

            let vec_fnames: Vec<_> = fnames
                .iter()
                .zip(ftypes.iter())
                .filter(|(_, ty)| is_vec_type(ty))
                .map(|(name, _)| name.clone())
                .collect();

            let vec_fnames_maybe_upper = maybe_upper_fields(py_uppercase, vec_fnames.clone());

            if vec_fnames.is_empty() {
                py_protocol.extend(quote! {
                    #[pyo3::pymethods]
                    impl #ident {
                        fn truncate(&mut self, field: &str, length: usize) -> pyo3::PyResult<()> {
                            Err(pyo3::exceptions::PyKeyError::new_err(format!("unknown or non-list field {field}")))
                        }
                    }
                });
            } else {
                py_protocol.extend(quote! {
                    #[pyo3::pymethods]
                    impl #ident {
                        fn truncate(&mut self, field: &str, length: usize) -> pyo3::PyResult<()> {
                            match field {
                                #(stringify!(#vec_fnames_maybe_upper) => {
                                    self.#vec_fnames.truncate(length);
                                }),*
                                _ => { return Err(pyo3::exceptions::PyKeyError::new_err(format!("unknown or non-list field {field}"))); }
                            }
                            Ok(())
                        }
                    }
                });
            }
        }
        syn::Fields::Unnamed(FieldsUnnamed { .. }) => {
            py_protocol.extend(quote! {
                #[pyo3::pymethods]
                impl #ident {
                    fn __repr__(&self) -> pyo3::PyResult<String> {
                        Ok(format!("{self:?}"))
                    }

                    fn truncate(&mut self, field: &str, length: usize) -> pyo3::PyResult<()> {
                        Err(pyo3::exceptions::PyKeyError::new_err(format!("unknown or non-list field {field}")))
                    }
                }
            });
        }
        syn::Fields::Unit => {
            panic!("PyStreamable does not support the unit type");
        }
    }

    py_protocol.extend(quote! {
        #[pyo3::pymethods]
        impl #ident {
            #[classmethod]
            #[pyo3(signature=(json_dict))]
            pub fn from_json_dict(cls: &pyo3::Bound<'_, pyo3::types::PyType>, py: pyo3::Python<'_>, json_dict: &pyo3::Bound<pyo3::PyAny>) -> pyo3::PyResult<pyo3::Py<pyo3::PyAny>> {
                use pyo3::prelude::PyAnyMethods;
                use pyo3::IntoPyObjectExt;
                use pyo3::Bound;
                use pyo3::type_object::PyTypeInfo;
                use std::borrow::Borrow;
                let rust_obj = Bound::new(py, <Self as #crate_name::from_json_dict::FromJsonDict>::from_json_dict(json_dict)?)?;

                if rust_obj.is_exact_instance(&cls) {
                    rust_obj.into_py_any(py)
                } else {
                    let rust_py = rust_obj.into_py_any(py)?;
                    let instance = cls.call_method1("from_parent", (rust_py.clone_ref(py),))?;
                    Ok(instance.into_any().unbind())
                }
            }

            pub fn to_json_dict(&self, py: pyo3::Python) -> pyo3::PyResult<pyo3::Py<pyo3::PyAny>> {
                #crate_name::to_json_dict::ToJsonDict::to_json_dict(self, py)
            }
        }
    });

    let streamable = quote! {
        #[pyo3::pymethods]
        impl #ident {
            #[classmethod]
            #[pyo3(name = "from_bytes")]
            pub fn py_from_bytes(cls: &pyo3::Bound<'_, pyo3::types::PyType>, py: pyo3::Python<'_>, blob: pyo3::buffer::PyBuffer<u8>) -> pyo3::PyResult<pyo3::Py<pyo3::PyAny>> {
                use pyo3::prelude::PyAnyMethods;
                use pyo3::IntoPyObjectExt;
                use pyo3::Bound;
                use pyo3::type_object::PyTypeInfo;
                use std::borrow::Borrow;

                if !blob.is_c_contiguous() {
                    panic!("from_bytes() must be called with a contiguous buffer");
                }
                let slice = unsafe {
                    std::slice::from_raw_parts(blob.buf_ptr() as *const u8, blob.len_bytes())
                };
                let rust_obj = Bound::new(py, <Self as #crate_name::Streamable>::from_bytes(slice)?)?;

                if rust_obj.is_exact_instance(&cls) {
                    rust_obj.into_py_any(py)
                } else {
                    let rust_py = rust_obj.into_py_any(py)?;
                    let instance = cls.call_method1("from_parent", (rust_py.clone_ref(py),))?;
                    Ok(instance.into_any().unbind())
                }
            }

            #[classmethod]
            #[pyo3(name = "from_bytes_unchecked")]
            pub fn py_from_bytes_unchecked(cls: &pyo3::Bound<'_, pyo3::types::PyType>, py: pyo3::Python<'_>, blob: pyo3::buffer::PyBuffer<u8>) -> pyo3::PyResult<pyo3::Py<pyo3::PyAny>> {
                use pyo3::prelude::PyAnyMethods;
                use pyo3::IntoPyObjectExt;
                use pyo3::Bound;
                use pyo3::type_object::PyTypeInfo;
                use std::borrow::Borrow;
                if !blob.is_c_contiguous() {
                    panic!("from_bytes_unchecked() must be called with a contiguous buffer");
                }
                let slice = unsafe {
                    std::slice::from_raw_parts(blob.buf_ptr() as *const u8, blob.len_bytes())
                };
                let rust_obj = Bound::new(py, <Self as #crate_name::Streamable>::from_bytes_unchecked(slice).map_err(|e| <#crate_name::chia_error::Error as Into<pyo3::PyErr>>::into(e))?)?;

                if rust_obj.is_exact_instance(&cls) {
                    rust_obj.into_py_any(py)
                } else {
                    let rust_py = rust_obj.into_py_any(py)?;
                    let instance = cls.call_method1("from_parent", (rust_py.clone_ref(py),))?;
                    Ok(instance.into_any().unbind())
                }
            }

            // returns the type as well as the number of bytes read from the buffer
            #[classmethod]
            #[pyo3(signature= (blob, trusted=false))]
            pub fn parse_rust<'p>(cls: &pyo3::Bound<'_, pyo3::types::PyType>, py: pyo3::Python<'_>, blob: pyo3::buffer::PyBuffer<u8>, trusted: bool) -> pyo3::PyResult<(pyo3::Py<pyo3::PyAny>, u32)> {
                use pyo3::prelude::PyAnyMethods;
                use pyo3::IntoPyObjectExt;
                use pyo3::Bound;
                use pyo3::type_object::PyTypeInfo;
                use std::borrow::Borrow;
                if !blob.is_c_contiguous() {
                    panic!("parse_rust() must be called with a contiguous buffer");
                }
                let slice = unsafe {
                    std::slice::from_raw_parts(blob.buf_ptr() as *const u8, blob.len_bytes())
                };
                let mut input = std::io::Cursor::<&[u8]>::new(slice);
                let rust_obj = if trusted {
                    <Self as #crate_name::Streamable>::parse::<true>(&mut input).map_err(|e| <#crate_name::chia_error::Error as Into<pyo3::PyErr>>::into(e)).map(|v| (v, input.position() as u32))
                } else {
                    <Self as #crate_name::Streamable>::parse::<false>(&mut input).map_err(|e| <#crate_name::chia_error::Error as Into<pyo3::PyErr>>::into(e)).map(|v| (v, input.position() as u32))
                }?;

                // Check if python class is different from rust class (in case of child classes)
                // if so call the python class's conversion code

                let rust_value = rust_obj.0;
                let position = rust_obj.1;
                let rust_bound = Bound::new(py, rust_value)?;

                if rust_bound.is_exact_instance(&cls) {
                    Ok((rust_bound.into_py_any(py)?, position))
                } else {
                    let rust_py = rust_bound.into_py_any(py)?;
                    let instance = cls.call_method1("from_parent", (rust_py.clone_ref(py),))?;
                    Ok((instance.into_any().unbind(), position))
                }
            }

            pub fn get_hash<'p>(&self, py: pyo3::Python<'p>) -> pyo3::PyResult<pyo3::Bound<'p, pyo3::types::PyAny>> {
                use pyo3::IntoPyObjectExt;
                use pyo3::types::PyModule;
                use pyo3::prelude::PyAnyMethods;
                let mut ctx = chia_sha2::Sha256::new();
                #crate_name::Streamable::update_digest(self, &mut ctx);
                let bytes_module = PyModule::import(py, "chia_rs.sized_bytes")?;
                let ty = bytes_module.getattr("bytes32")?;
                let digest = ctx.finalize().into_py_any(py)?;
                ty.call1((digest,))
            }
            #[pyo3(name = "to_bytes")]
            pub fn py_to_bytes<'p>(&self, py: pyo3::Python<'p>) -> pyo3::PyResult<pyo3::Bound<'p, pyo3::types::PyBytes>> {
                let mut writer = Vec::<u8>::new();
                #crate_name::Streamable::stream(self, &mut writer).map_err(|e| <#crate_name::chia_error::Error as Into<pyo3::PyErr>>::into(e))?;
                Ok(pyo3::types::PyBytes::new(py, &writer))
            }

            pub fn stream_to_bytes<'p>(&self, py: pyo3::Python<'p>) -> pyo3::PyResult<pyo3::Bound<'p, pyo3::types::PyBytes>> {
                self.py_to_bytes(py)
            }

            pub fn __bytes__<'p>(&self, py: pyo3::Python<'p>) -> pyo3::PyResult<pyo3::Bound<'p, pyo3::types::PyBytes>> {
                self.py_to_bytes(py)
            }

            pub fn __deepcopy__<'p>(&self, memo: &pyo3::Bound<pyo3::PyAny>) -> pyo3::PyResult<Self> {
                Ok(self.clone())
            }

            pub fn __copy__<'p>(&self) -> pyo3::PyResult<Self> {
                Ok(self.clone())
            }
        }
    };
    py_protocol.extend(streamable);

    if py_pickle {
        let pickle = quote! {
            #[pyo3::pymethods]
            impl #ident {
                pub fn __setstate__(
                    &mut self,
                    state: &pyo3::Bound<pyo3::types::PyBytes>,
                ) -> pyo3::PyResult<()> {
                    use chia_traits::Streamable;
                    use pyo3::types::PyBytesMethods;

                    *self = Self::parse::<true>(&mut std::io::Cursor::new(state.as_bytes()))?;

                    Ok(())
                }

                pub fn __getstate__<'py>(
                    &self,
                    py: pyo3::Python<'py>,
                ) -> pyo3::PyResult<pyo3::Bound<'py, pyo3::types::PyBytes>> {
                    self.py_to_bytes(py)
                }

                pub fn __getnewargs__<'py>(&self, py: pyo3::Python<'py>) -> pyo3::PyResult<pyo3::Bound<'py, pyo3::types::PyTuple>> {
                    let mut args = Vec::new();
                    #( args.push(#crate_name::ChiaToPython::to_python(&self.#fnames, py)?); )*
                    pyo3::types::PyTuple::new(py, args)
                }
            }
        };
        py_protocol.extend(pickle);
    }

    py_protocol.into()
}

/// Mark a named field with `#[py_json_default]` to use its Rust default when the key is absent.
/// Mark a named struct with `#[py_json_validate]` to call its `validate()` method
/// after decoding all fields, including when the struct is nested in another object.
#[proc_macro_derive(
    PyJsonDict,
    attributes(py_uppercase, py_json_default, py_json_validate)
)]
pub fn py_json_dict_macro(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let found_crate = crate_name("chia-traits").expect("chia-traits is present in `Cargo.toml`");

    let crate_name = match found_crate {
        FoundCrate::Itself => quote!(crate),
        FoundCrate::Name(name) => {
            let ident = Ident::new(&name, Span::call_site());
            quote!(#ident)
        }
    };

    let DeriveInput {
        ident, data, attrs, ..
    } = parse_macro_input!(input);

    let mut py_uppercase = false;
    for attr in &attrs {
        if attr.path().is_ident("py_uppercase") {
            py_uppercase = true;
        }
    }

    let validate = if let Some(attr) = attrs
        .iter()
        .find(|attr| attr.path().is_ident("py_json_validate"))
    {
        if !matches!(&data, syn::Data::Struct(s) if matches!(s.fields, syn::Fields::Named(_))) {
            return syn::Error::new_spanned(attr, "#[py_json_validate] requires a named struct")
                .into_compile_error()
                .into();
        }
        Some(quote!(value.validate()?;))
    } else {
        None
    };
    let fields = match data {
        syn::Data::Struct(s) => s.fields,
        syn::Data::Enum(_) => {
            return quote! {
                impl #crate_name::to_json_dict::ToJsonDict for #ident {
                    fn to_json_dict(&self, py: pyo3::Python) -> pyo3::PyResult<pyo3::Py<pyo3::PyAny>> {
                        <u8 as #crate_name::to_json_dict::ToJsonDict>::to_json_dict(&(*self as u8), py)
                    }
                }

                impl #crate_name::from_json_dict::FromJsonDict for #ident {
                    fn from_json_dict(o: &pyo3::Bound<pyo3::PyAny>) -> pyo3::PyResult<Self> {
                        let v = <u8 as #crate_name::from_json_dict::FromJsonDict>::from_json_dict(o)?;
                        <Self as #crate_name::Streamable>::parse::<false>(&mut std::io::Cursor::<&[u8]>::new(&[v])).map_err(|e| e.into())
                    }
                }
            }
            .into();
        }
        syn::Data::Union(_) => {
            panic!("PyJsonDict only support struct");
        }
    };

    let mut py_protocol = quote! {};

    match fields {
        syn::Fields::Named(FieldsNamed { named, .. }) => {
            let mut fnames = Vec::<Ident>::new();
            for f in &named {
                fnames.push(f.ident.as_ref().unwrap().clone());
            }

            let fnames_maybe_upper = maybe_upper_fields(py_uppercase, fnames.clone());

            let field_decoders = named.iter().zip(&fnames_maybe_upper).map(|(field, name)| {
                let ty = &field.ty;
                let decode = quote!(<#ty as #crate_name::from_json_dict::FromJsonDict>::from_json_dict);
                if field.attrs.iter().any(|attr| attr.path().is_ident("py_json_default")) {
                    quote! {
                        match o.get_item(stringify!(#name)) {
                            Ok(value) => #decode(&value)?,
                            Err(err) if err.is_instance_of::<pyo3::exceptions::PyKeyError>(o.py()) => <#ty as ::core::default::Default>::default(),
                            Err(err) => return Err(err),
                        }
                    }
                } else {
                    quote!(#decode(&o.get_item(stringify!(#name))?)?)
                }
            });

            py_protocol.extend( quote! {

                impl #crate_name::to_json_dict::ToJsonDict for #ident {
                    fn to_json_dict(&self, py: pyo3::Python) -> pyo3::PyResult<pyo3::Py<pyo3::PyAny>> {
                        use pyo3::prelude::PyDictMethods;
                        let ret = pyo3::types::PyDict::new(py);
                        #(ret.set_item(stringify!(#fnames_maybe_upper), self.#fnames.to_json_dict(py)?)?);*;
                        Ok(ret.into_any().unbind())
                    }
                }

                impl #crate_name::from_json_dict::FromJsonDict for #ident {
                    fn from_json_dict(o: &pyo3::Bound<pyo3::PyAny>) -> pyo3::PyResult<Self> {
                        use pyo3::prelude::PyAnyMethods;
                        let value = Self {
                            #(#fnames: #field_decoders,)*
                        };
                        #validate
                        Ok(value)
                    }
                }
            });
        }
        syn::Fields::Unnamed(FieldsUnnamed { unnamed, .. }) if unnamed.len() == 1 => {
            let field = unnamed.first().expect("match arm if requires 1 item");
            if let Some(attr) = field
                .attrs
                .iter()
                .find(|a| a.path().is_ident("py_json_default"))
            {
                return syn::Error::new_spanned(attr, "#[py_json_default] requires a named field")
                    .into_compile_error()
                    .into();
            }
            let ftype = &field.ty;

            py_protocol.extend( quote! {

                impl #crate_name::to_json_dict::ToJsonDict for #ident {
                    fn to_json_dict(&self, py: pyo3::Python) -> pyo3::PyResult<pyo3::Py<pyo3::PyAny>> {
                        self.0.to_json_dict(py)
                    }
                }

                impl #crate_name::from_json_dict::FromJsonDict for #ident {
                    fn from_json_dict(o: &pyo3::Bound<pyo3::PyAny>) -> pyo3::PyResult<Self> {
                        Ok(Self(
                            <#ftype as #crate_name::from_json_dict::FromJsonDict>::from_json_dict(&o)?
                        ))
                    }
                }
            });
        }
        _ => {
            panic!("PyJsonDict only supports named structs and single field unnamed structs");
        }
    }

    py_protocol.into()
}

#[proc_macro_derive(PyGetters, attributes(py_uppercase))]
pub fn py_getters_macro(input: proc_macro::TokenStream) -> proc_macro::TokenStream {
    let DeriveInput {
        ident, data, attrs, ..
    } = parse_macro_input!(input);

    let mut py_uppercase = false;
    for attr in &attrs {
        if attr.path().is_ident("py_uppercase") {
            py_uppercase = true;
        }
    }

    let syn::Data::Struct(s) = data else {
        panic!("python binding only support struct");
    };

    let syn::Fields::Named(FieldsNamed { named, .. }) = s.fields else {
        panic!("python binding only support struct");
    };

    let found_crate = crate_name("chia-traits").expect("chia-traits is present in `Cargo.toml`");

    let crate_name = match found_crate {
        FoundCrate::Itself => quote!(crate),
        FoundCrate::Name(name) => {
            let ident = Ident::new(&name, Span::call_site());
            quote!(#ident)
        }
    };

    let mut fnames = Vec::<Ident>::new();
    let mut ftypes = Vec::<syn::Type>::new();
    for f in named {
        fnames.push(f.ident.unwrap());
        ftypes.push(f.ty);
    }

    let fnames_maybe_upper = maybe_upper_fields(py_uppercase, fnames.clone());

    let ret = quote! {
        #[pyo3::pymethods]
        impl #ident {
            #(
            #[getter]
            fn #fnames_maybe_upper<'a> (&self, py: pyo3::Python<'a>) -> pyo3::PyResult<pyo3::Bound<'a, pyo3::PyAny>> {
                #crate_name::ChiaToPython::to_python(&self.#fnames, py)
            }
            )*
        }
    };

    ret.into()
}
