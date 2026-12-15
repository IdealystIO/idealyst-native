//! ServerFnEntry exists only in server builds and erases the signature.
//! Read client-visible signatures from the project's Rust modules alongside
//! the host's public-name pass. Never invoke project code for discovery.
use design_model::{vocab::ServerFn, Vocabulary};
use std::path::Path;
use syn::{GenericArgument, Item, PathArguments, Type};

pub fn fill(v: &mut Vocabulary, root: &Path) {
    let src = root.join("src");
    file(v, &src.join("lib.rs"), &src, "crate");
}
fn file(v: &mut Vocabulary, path: &Path, dir: &Path, prefix: &str) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    if let Ok(parsed) = syn::parse_file(&text) {
        items(v, parsed.items, dir, prefix)
    }
}
fn visible(vis: &syn::Visibility) -> bool {
    matches!(vis, syn::Visibility::Public(_))
        || matches!(vis,syn::Visibility::Restricted(s) if s.path.is_ident("crate"))
}
fn items(v: &mut Vocabulary, items_in: Vec<Item>, dir: &Path, prefix: &str) {
    for item in items_in {
        match item {
            Item::Mod(m) if visible(&m.vis) => {
                let next = dir.join(m.ident.to_string());
                let prefix = format!("{prefix}::{}", m.ident);
                if let Some((_, inner)) = m.content {
                    items(v, inner, &next, &prefix)
                } else {
                    let path = next.with_extension("rs");
                    let path = if path.exists() {
                        path
                    } else {
                        next.join("mod.rs")
                    };
                    file(v, &path, &next, &prefix)
                }
            }
            Item::Fn(f)
                if visible(&f.vis)
                    && f.sig.asyncness.is_some()
                    && f.attrs.iter().any(|a| {
                        a.path()
                            .segments
                            .last()
                            .is_some_and(|s| s.ident == "server")
                    }) =>
            {
                if let Some(spec) = signature(&f.sig) {
                    v.server_fns
                        .insert(format!("{prefix}::{}", f.sig.ident), spec);
                }
            }
            _ => {}
        }
    }
}
fn segment(ty: &Type) -> Option<&syn::PathSegment> {
    let Type::Path(path) = ty else { return None };
    path.path.segments.last()
}
fn first(s: &syn::PathSegment) -> Option<&Type> {
    let PathArguments::AngleBracketed(args) = &s.arguments else {
        return None;
    };
    let GenericArgument::Type(t) = args.args.first()? else {
        return None;
    };
    Some(t)
}
fn signature(sig: &syn::Signature) -> Option<ServerFn> {
    let mut args = Vec::new();
    for input in &sig.inputs {
        let syn::FnArg::Typed(arg) = input else {
            return None;
        };
        if arg.attrs.iter().any(|a| a.path().is_ident("ctx")) {
            continue;
        }
        let syn::Pat::Ident(name) = arg.pat.as_ref() else {
            return None;
        };
        let ty = segment(&arg.ty)?.ident.to_string();
        if !matches!(ty.as_str(), "String" | "bool" | "i32" | "u32" | "f64") {
            return None;
        }
        args.push((name.ident.to_string(), ty));
    }
    let syn::ReturnType::Type(_, ty) = &sig.output else {
        return None;
    };
    let result = segment(ty)?;
    if result.ident != "Result" {
        return None;
    }
    let collection = segment(first(result)?).is_some_and(|s| {
        s.ident == "Vec"
            && first(s)
                .and_then(segment)
                .is_some_and(|i| i.ident == "String")
    });
    Some(ServerFn { args, collection })
}
