use proc_macro::TokenStream;
use proc_macro_crate::{FoundCrate, crate_name};
use proc_macro2::{Ident, Span, TokenStream as TokenStream2};
use quote::quote;
use syn::{
    Attribute, Expr, ExprLit, FnArg, GenericArgument, ImplItem, ItemImpl, Lit, Meta, MetaNameValue,
    PathArguments, ReturnType, Signature, Token, Type, parse_macro_input, parse_quote,
    punctuated::Punctuated,
};

#[proc_macro_attribute]
pub fn rpc_service(args: TokenStream, item: TokenStream) -> TokenStream {
    if !args.is_empty() {
        return syn::Error::new(
            Span::call_site(),
            "rpc_service does not accept arguments yet",
        )
        .to_compile_error()
        .into();
    }

    let mut item_impl = parse_macro_input!(item as ItemImpl);

    if item_impl.trait_.is_some() {
        return syn::Error::new_spanned(
            &item_impl.self_ty,
            "rpc_service can only be used on inherent impl blocks",
        )
        .to_compile_error()
        .into();
    }

    let mut routes: Vec<Route> = Vec::new();
    let mut errors = Vec::new();

    for item in &mut item_impl.items {
        let ImplItem::Fn(method) = item else {
            continue;
        };

        let rpc_attrs = take_rpc_attrs(&mut method.attrs);

        for attr in rpc_attrs {
            match parse_rpc_method(&attr)
                .and_then(|rpc_method| validate_method(&method.sig, rpc_method))
            {
                Ok(route) => routes.push(route),
                Err(err) => errors.push(err),
            }
        }
    }

    if routes.is_empty() {
        errors.push(syn::Error::new_spanned(
            &item_impl.self_ty,
            "rpc_service requires at least one method annotated with #[rpc(method = \"...\")]",
        ));
    }

    if !errors.is_empty() {
        let diagnostics = errors.into_iter().map(|err| err.to_compile_error());
        return quote! {
            #item_impl
            #(#diagnostics)*
        }
        .into();
    }

    let self_ty = &item_impl.self_ty;
    let generics = &item_impl.generics;
    let (impl_generics, _, where_clause) = generics.split_for_impl();
    let rustdge = match rustdge_crate_path() {
        Ok(path) => path,
        Err(err) => {
            let diagnostic = err.to_compile_error();
            return quote! {
                #item_impl
                #diagnostic
            }
            .into();
        }
    };
    let bounds = routes.iter().map(|route| route.bounds(&rustdge));
    let registrations = routes.iter().map(Route::registration);

    quote! {
        #item_impl

        impl #impl_generics #self_ty #where_clause {
            pub fn register_rpc<M>(
                server: &mut #rustdge::RpcServer<M>,
                service: ::std::sync::Arc<Self>,
            )
            where
                M: Clone + Send + Sync + 'static,
                Self: Send + Sync + 'static,
                #(#bounds)*
            {
                #(#registrations)*
            }
        }
    }
    .into()
}

fn rustdge_crate_path() -> syn::Result<TokenStream2> {
    match crate_name("rustdge") {
        Ok(FoundCrate::Itself) => Ok(quote!(crate)),
        Ok(FoundCrate::Name(name)) => {
            let ident = Ident::new(&name, Span::call_site());
            Ok(quote!(::#ident))
        }
        Err(err) => Err(syn::Error::new(
            Span::call_site(),
            format!("failed to resolve the `rustdge` dependency: {err}"),
        )),
    }
}

struct Route {
    name: Lit,
    method: syn::Ident,
    request_ty: Type,
    response: Response,
}

enum Response {
    Value(Box<Type>),
    Result { ok: Box<Type>, err: Box<Type> },
}

impl Response {
    fn is_result(&self) -> bool {
        matches!(self, Response::Result { .. })
    }
}

impl Route {
    fn bounds(&self, rustdge: &TokenStream2) -> TokenStream2 {
        let request_ty = &self.request_ty;

        match &self.response {
            Response::Value(response_ty) => quote! {
                M: #rustdge::Unmarshal<#request_ty>
                    + #rustdge::Marshal<#response_ty>
                    + #rustdge::WireCodec,
                #request_ty: 'static,
                #response_ty: 'static,
            },
            Response::Result { ok, err } => quote! {
                M: #rustdge::Unmarshal<#request_ty>
                    + #rustdge::Marshal<#ok>
                    + #rustdge::WireCodec,
                #request_ty: 'static,
                #ok: 'static,
                #err: ::std::string::ToString + 'static,
            },
        }
    }

    fn registration(&self) -> TokenStream2 {
        let name = &self.name;
        let method = &self.method;

        if self.response.is_result() {
            quote! {
                server.register_service_result(#name, service.clone(), Self::#method);
            }
        } else {
            quote! {
                server.register_service(#name, service.clone(), Self::#method);
            }
        }
    }
}

fn take_rpc_attrs(attrs: &mut Vec<Attribute>) -> Vec<Attribute> {
    let mut rpc_attrs = Vec::new();
    let mut remaining = Vec::with_capacity(attrs.len());

    for attr in attrs.drain(..) {
        if is_rpc_attr(&attr) {
            rpc_attrs.push(attr);
        } else {
            remaining.push(attr);
        }
    }

    *attrs = remaining;
    rpc_attrs
}

fn is_rpc_attr(attr: &Attribute) -> bool {
    attr.path()
        .segments
        .last()
        .is_some_and(|segment| segment.ident == "rpc")
}

fn parse_rpc_method(attr: &Attribute) -> syn::Result<Lit> {
    let Meta::List(list) = &attr.meta else {
        return Err(syn::Error::new_spanned(
            attr,
            "expected #[rpc(method = \"Service.Method\")]",
        ));
    };

    let args = list.parse_args_with(Punctuated::<MetaNameValue, Token![,]>::parse_terminated)?;

    if args.len() != 1 {
        return Err(syn::Error::new_spanned(
            attr,
            "expected exactly one argument: #[rpc(method = \"Service.Method\")]",
        ));
    }

    let arg = args.into_iter().next().unwrap();

    if !arg.path.is_ident("method") {
        return Err(syn::Error::new_spanned(
            arg.path,
            "only `method` is supported in #[rpc(...)]",
        ));
    }

    let Expr::Lit(ExprLit {
        lit: Lit::Str(method),
        ..
    }) = arg.value
    else {
        return Err(syn::Error::new_spanned(
            arg.value,
            "`method` must be a string literal",
        ));
    };

    Ok(Lit::Str(method))
}

fn validate_method(sig: &Signature, name: Lit) -> syn::Result<Route> {
    if sig.asyncness.is_some() {
        return Err(syn::Error::new_spanned(
            sig,
            "rpc methods cannot be async; use a synchronous service method and async transport",
        ));
    }

    let mut inputs = sig.inputs.iter();
    let receiver = inputs.next().ok_or_else(|| {
        syn::Error::new_spanned(sig, "rpc methods must take &self and one request argument")
    })?;

    let FnArg::Receiver(receiver) = receiver else {
        return Err(syn::Error::new_spanned(
            receiver,
            "rpc methods must take &self as the first argument",
        ));
    };

    if receiver.reference.is_none() || receiver.mutability.is_some() {
        return Err(syn::Error::new_spanned(
            receiver,
            "rpc methods must use an immutable &self receiver",
        ));
    }

    let request_arg = inputs.next().ok_or_else(|| {
        syn::Error::new_spanned(sig, "rpc methods must take one request argument")
    })?;

    let FnArg::Typed(request_arg) = request_arg else {
        return Err(syn::Error::new_spanned(
            request_arg,
            "rpc request argument must be a typed argument",
        ));
    };

    if inputs.next().is_some() {
        return Err(syn::Error::new_spanned(
            sig,
            "rpc methods must take exactly one request argument",
        ));
    }

    Ok(Route {
        name,
        method: sig.ident.clone(),
        request_ty: (*request_arg.ty).clone(),
        response: response(&sig.output)?,
    })
}

fn response(output: &ReturnType) -> syn::Result<Response> {
    let ReturnType::Type(_, ty) = output else {
        return Ok(Response::Value(Box::new(parse_quote!(()))));
    };

    let syn::Type::Path(path) = ty.as_ref() else {
        return Ok(Response::Value(Box::new((**ty).clone())));
    };

    let Some(segment) = path.path.segments.last() else {
        return Ok(Response::Value(Box::new((**ty).clone())));
    };

    if segment.ident != "Result" {
        return Ok(Response::Value(Box::new((**ty).clone())));
    }

    let PathArguments::AngleBracketed(arguments) = &segment.arguments else {
        return Err(syn::Error::new_spanned(
            ty,
            "Result return type must specify Ok and Err types",
        ));
    };

    let mut types = arguments.args.iter().filter_map(|arg| match arg {
        GenericArgument::Type(ty) => Some(ty.clone()),
        _ => None,
    });

    let Some(ok) = types.next() else {
        return Err(syn::Error::new_spanned(
            ty,
            "Result return type must specify an Ok type",
        ));
    };
    let Some(err) = types.next() else {
        return Err(syn::Error::new_spanned(
            ty,
            "Result return type must specify an Err type",
        ));
    };

    if types.next().is_some() {
        return Err(syn::Error::new_spanned(
            ty,
            "Result return type must contain exactly two type arguments",
        ));
    }

    Ok(Response::Result {
        ok: Box::new(ok),
        err: Box::new(err),
    })
}
