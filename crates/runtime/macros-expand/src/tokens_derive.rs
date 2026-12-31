//! `#[derive(Tokens)]`: an ordinary struct becomes a token set.
//!
//! Every field is a token (a `TokenLeaf` — `Color`, `Length`, `f32`, a
//! `Tokenized<_>`, or an author newtype) or a namespace (another
//! `#[derive(Tokens)]` struct). The derive cannot tell which from the
//! field's type — a proc macro sees only the type's spelling — so it emits
//! the same code for both and lets the `TokenField` trait decide: the
//! blanket impl over `TokenLeaf` answers for leaves, the nested derive's
//! own impl for namespaces. For the same reason each field gets BOTH an
//! accessor method and an accessor field of the same name: a leaf is read
//! as `t.surface()`, a namespace is walked as `t.accent.soft_bg()`
//! (`t.accent()` works too). A leaf's field holds a `LeafSlot`, which has
//! no methods.
//!
//! Emitted for `struct AppTheme { surface: Color, accent: Swatch }`:
//!
//! - `struct AppThemeTokens<R>` — the accessor namespace, generic over the
//!   theme ROOT `R` whose name table its methods index (see
//!   `runtime_vocabulary::tokens` for why names are resolved at the root);
//! - `impl TokenField for AppTheme` — the field tree as `const` data, the
//!   leaf count, and the accessor/value plumbing;
//! - `impl Tokens for AppTheme` — `.with`, and the install family.
//!
//! With `#[tokens(default = path)]` the struct is a THEME, and also gets
//! `impl TokenTheme` (the const-evaluated name and path tables, the
//! default instance), `impl TokenVocabulary` (so `stylesheet! { X<AppTheme> }`
//! binds `AppThemeTokens<AppTheme>`), a forced evaluation of the name
//! table (a collision is a compile error at the definition, not at first
//! use), and the catalog registration.
//!
//! Struct attributes:
//!
//! - `default = path::to::fn` — makes it a theme (fallbacks come from it);
//! - `prefix = "app"` — prefixes every token name (theme only);
//! - `vocabulary = "Name"` — the name the MCP catalog lists the vocabulary
//!   under, when sheets name it through another type (idea-theme's sheets
//!   write `<IdeaThemeRef>`; theme only, defaults to the struct's name);
//! - `as = Kind` — every field installs as `Kind` (see the field form);
//! - `computed(name: Type = path::to::fn, …)` — a token with no stored
//!   field: its value is `fn(&Self) -> Type` (`Type` a `TokenLeaf`),
//!   appended after the fields. For a value that is a property of the
//!   theme rather than a knob on it (idea's `radius-pill` is always
//!   `Length::Full`): a stored field would invite setting it to something
//!   meaningless, and an extra struct field would break every literal
//!   that builds the struct. `= "mix(self.border, black, 10%)"` in place
//!   of a function is a formula over the theme's colours, the ones
//!   `derived!` takes ([`crate::theme`]), computed at install;
//! - `tones` — this namespace is a tone group and its fields, all of one
//!   type, are the members (idea's `Intents`): what the design tools read.
//!   The accessors stay a namespace's. A `computed` formula here gives every
//!   member the token (`intent-primary-soft-bg-hover`), `self.` being the
//!   member; it installs, and has no accessor;
//! - `also = "intent"` — beside `tones`: the group has the members of the
//!   theme's group `intent` too, each token the value that member has there.
//!
//! Field attributes:
//!
//! - `skip` — not a token: kept on the struct, absent from the vocabulary;
//! - `rename = "name"` — the field is reached as `t.name` and its token
//!   segment is `name` (idea's `colors` field is the `color` namespace).
//!   One attribute moves both because the accessor path IS the token name;
//!   renaming only one of them would let `t.x.y()` name a token not
//!   spelled `x-y`;
//! - `as = Kind` — a leaf that installs as registry kind `Kind` (`Color`,
//!   `Length`, `f32`), converted with `From` (idea stores spacing as `f32`
//!   and installs it as `Length::Px`);
//! - `flatten` — embed another token set: its tokens keep their own names
//!   and accessor paths (`t.color.surface()` reaches the embedded set
//!   through `Deref`), the embedding set adds its own. One per struct.
//!   A name or accessor shared with the embedded set is a compile error;
//! - `app_background` — this `Color` leaf themes the host surface; one per
//!   theme, on the theme's own fields;
//! - `tones` — a tone group: the field is a `ToneGroup<Shape>` (one `Shape`
//!   per open tone key), its accessor takes a tone —
//!   `t.intent(tone).solid_bg()` names `intent-<key>-solid-bg` — and its
//!   members install under those names. `Shape` is a set with no tone
//!   group of its own. Takes `rename`, nothing else.

use proc_macro2::{Span, TokenStream as TokenStream2};
use quote::{format_ident, quote, quote_spanned};
use syn::parse::{Parse, ParseStream};
use syn::punctuated::Punctuated;
use syn::spanned::Spanned;
use runtime_macros_declarative::formula::Formula;
use syn::{Data, DeriveInput, Fields, LitStr};

/// One `computed(name: Type = …)` entry.
pub(crate) struct Computed {
    pub name: syn::Ident,
    pub ty: syn::Type,
    pub from: ComputedFrom,
}

pub(crate) enum ComputedFrom {
    /// `path::to::fn`, given the struct.
    Func(syn::Path),
    /// `"mix(self.border, black, 10%)"`.
    Formula(Formula),
}

impl Parse for Computed {
    fn parse(input: ParseStream) -> syn::Result<Self> {
        let name = input.parse()?;
        input.parse::<syn::Token![:]>()?;
        let ty = input.parse()?;
        input.parse::<syn::Token![=]>()?;
        let from = if input.peek(LitStr) {
            let lit: LitStr = input.parse()?;
            ComputedFrom::Formula(Formula::parse(&lit.value()).map_err(|e| syn::Error::new(lit.span(), e))?)
        } else {
            ComputedFrom::Func(input.parse()?)
        };
        Ok(Computed { name, ty, from })
    }
}

pub(crate) struct StructAttrs {
    pub default: Option<syn::Path>,
    pub prefix: Option<LitStr>,
    pub vocabulary: Option<LitStr>,
    pub as_kind: Option<syn::Type>,
    pub computed: Vec<Computed>,
    pub tones: Option<Span>,
    pub also: Option<LitStr>,
}

#[derive(Default)]
pub(crate) struct FieldAttrs {
    pub skip: bool,
    pub app_background: bool,
    pub flatten: bool,
    pub tones: bool,
    pub rename: Option<LitStr>,
    pub as_kind: Option<syn::Type>,
}

pub(crate) fn struct_attrs(input: &DeriveInput) -> syn::Result<StructAttrs> {
    let mut out = StructAttrs { default: None, prefix: None, vocabulary: None, as_kind: None, computed: Vec::new(), tones: None, also: None };
    for attr in input.attrs.iter().filter(|a| a.path().is_ident("tokens")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("default") {
                out.default = Some(meta.value()?.parse()?);
                Ok(())
            } else if meta.path.is_ident("prefix") {
                let lit: LitStr = meta.value()?.parse()?;
                let v = lit.value();
                if v.is_empty() || !v.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
                    return Err(syn::Error::new(lit.span(), "a token prefix is lowercase kebab case (`app`, `brand-ui`)"));
                }
                out.prefix = Some(lit);
                Ok(())
            } else if meta.path.is_ident("vocabulary") {
                out.vocabulary = Some(meta.value()?.parse()?);
                Ok(())
            } else if meta.path.is_ident("as") {
                out.as_kind = Some(meta.value()?.parse()?);
                Ok(())
            } else if meta.path.is_ident("computed") {
                let content;
                syn::parenthesized!(content in meta.input);
                let list = Punctuated::<Computed, syn::Token![,]>::parse_terminated(&content)?;
                out.computed.extend(list);
                Ok(())
            } else if meta.path.is_ident("tones") {
                out.tones = Some(meta.path.span());
                Ok(())
            } else if meta.path.is_ident("also") {
                out.also = Some(meta.value()?.parse()?);
                Ok(())
            } else {
                Err(meta.error(
                    "unknown `tokens` attribute on a struct; expected `default = path::to::fn`, `prefix = \"…\"`, \
                     `vocabulary = \"…\"`, `as = Kind`, `computed(name: Type = path::to::fn)`, `tones` or \
                     `also = \"…\"`",
                ))
            }
        })?;
    }
    if let (Some(also), None) = (&out.also, out.tones) {
        return Err(syn::Error::new(also.span(), "`also` names another tone group whose members this one has too; add `tones`"));
    }
    if let (Some(span), true) = (out.tones, out.default.is_some() || out.as_kind.is_some()) {
        return Err(syn::Error::new(span, "`tones` makes a namespace a tone group: it goes on the struct a theme's field holds, without `default` or `as`"));
    }
    if out.default.is_none() {
        for (lit, what) in [(&out.prefix, "prefix"), (&out.vocabulary, "vocabulary")] {
            if let Some(lit) = lit {
                return Err(syn::Error::new(
                    lit.span(),
                    format!("`{what}` applies to a theme; add `default = path::to::fn` to make this struct a theme"),
                ));
            }
        }
    }
    Ok(out)
}

pub(crate) fn field_attrs(field: &syn::Field) -> syn::Result<FieldAttrs> {
    let mut out = FieldAttrs::default();
    for attr in field.attrs.iter().filter(|a| a.path().is_ident("tokens")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("skip") {
                out.skip = true;
                Ok(())
            } else if meta.path.is_ident("app_background") {
                out.app_background = true;
                Ok(())
            } else if meta.path.is_ident("flatten") {
                out.flatten = true;
                Ok(())
            } else if meta.path.is_ident("tones") {
                out.tones = true;
                Ok(())
            } else if meta.path.is_ident("rename") {
                let lit: LitStr = meta.value()?.parse()?;
                if syn::parse_str::<syn::Ident>(&lit.value()).is_err() || lit.value().starts_with("r#") {
                    return Err(syn::Error::new(lit.span(), "`rename` takes the accessor name to use — a plain identifier (`color`)"));
                }
                out.rename = Some(lit);
                Ok(())
            } else if meta.path.is_ident("as") {
                out.as_kind = Some(meta.value()?.parse()?);
                Ok(())
            } else {
                Err(meta.error(
                    "unknown `tokens` attribute on a field; expected `skip`, `rename = \"…\"`, `as = Kind`, \
                     `flatten`, `tones` or `app_background`",
                ))
            }
        })?;
    }
    let span = field.span();
    if out.skip && (out.app_background || out.flatten || out.tones || out.rename.is_some() || out.as_kind.is_some()) {
        return Err(syn::Error::new(span, "a `skip`ped field is not a token; it takes no other `tokens` attribute"));
    }
    if out.flatten && (out.rename.is_some() || out.as_kind.is_some() || out.app_background) {
        return Err(syn::Error::new(
            span,
            "a `flatten`ed field contributes the embedded set's own names — it takes no `rename`, `as` or `app_background`",
        ));
    }
    if out.tones && (out.flatten || out.as_kind.is_some() || out.app_background) {
        return Err(syn::Error::new(
            span,
            "a `tones` field is a tone group (a `ToneGroup<Shape>`) — it takes no `flatten`, `as` or `app_background`",
        ));
    }
    Ok(out)
}

/// `soft_bg` → (`soft-bg`, `soft_bg`); a raw identifier loses its `r#`.
pub(crate) fn segments(name: &str) -> (String, String) {
    let path = name.trim_start_matches("r#").to_string();
    (path.replace('_', "-"), path)
}

/// The set as data, for a tool that reads it from source: what [`derive`]
/// makes of each field, by the names the source has for the types
/// (docs/specs/3868-design-primitives.md §9.7).
///
/// ```json
/// {"theme": true, "prefix": "app", "tones": true, "also": "intent",
///  "fields": [{"field": "colors", "type": "AppColors", "name": "color", "kind": "Length",
///              "skip": true, "flatten": true, "tones": true}],
///  "computed": [{"name": "pill", "type": "Length", "fn": "pill_length", "formula": "…"}]}
/// ```
pub(crate) fn shape(input: &DeriveInput) -> syn::Result<serde_json::Value> {
    use runtime_macros_declarative::theme::type_path;
    use serde_json::json;
    let attrs = struct_attrs(input)?;
    let Data::Struct(syn::DataStruct { fields: Fields::Named(named), .. }) = &input.data else {
        return Err(syn::Error::new(input.ident.span(), "#[derive(Tokens)] needs a struct with named fields"));
    };
    let kind = |ty: &Option<syn::Type>| ty.as_ref().or(attrs.as_kind.as_ref()).and_then(type_path);
    let mut fields = Vec::new();
    for field in &named.named {
        let fa = field_attrs(field)?;
        let own = segments(&field.ident.as_ref().expect("named field").to_string()).1;
        let last = |ty: &syn::Type| match ty {
            syn::Type::Path(p) => p.path.segments.last().map(|s| s.ident.to_string()),
            _ => None,
        };
        // A tone group's shape is `ToneGroup<Shape>`'s argument, and a value
        // held in one of the framework's wrappers is of the wrapped type.
        let shape = match last(&field.ty).as_deref() {
            _ if fa.tones => type_argument(&field.ty).and_then(type_path),
            Some("Tokenized") => type_argument(&field.ty).and_then(type_path),
            Some("Derived") => type_argument(&field.ty).map_or_else(|| Some("Color".to_string()), type_path),
            _ => type_path(&field.ty),
        };
        let mut out = json!({ "field": own, "type": shape });
        if let Some(name) = &fa.rename {
            out["name"] = name.value().into();
        }
        if let (Some(kind), false) = (kind(&fa.as_kind), fa.flatten || fa.tones) {
            out["kind"] = kind.into();
        }
        for (flag, on) in [("skip", fa.skip), ("flatten", fa.flatten), ("tones", fa.tones)] {
            if on {
                out[flag] = true.into();
            }
        }
        fields.push(out);
    }
    let computed: Vec<serde_json::Value> = attrs
        .computed
        .iter()
        .map(|c| {
            let mut out = json!({ "name": segments(&c.name.to_string()).1, "type": type_path(&c.ty) });
            match &c.from {
                ComputedFrom::Func(f) => {
                    let segments: Vec<String> = f.segments.iter().map(|s| s.ident.to_string()).collect();
                    out["fn"] = segments.join("::").into();
                }
                ComputedFrom::Formula(f) => out["formula"] = f.to_string().into(),
            }
            out
        })
        .collect();
    let mut out = json!({ "fields": fields, "computed": computed });
    if attrs.default.is_some() {
        out["theme"] = true.into();
    }
    if attrs.tones.is_some() {
        out["tones"] = true.into();
    }
    if let Some(prefix) = &attrs.prefix {
        out["prefix"] = prefix.value().into();
    }
    if let Some(also) = &attrs.also {
        out["also"] = runtime_macros_declarative::formula::kebab(&also.value()).into();
    }
    Ok(out)
}

/// `T` of `Wrapper<T>`.
fn type_argument(ty: &syn::Type) -> Option<&syn::Type> {
    let syn::Type::Path(p) = ty else { return None };
    match &p.path.segments.last()?.arguments {
        syn::PathArguments::AngleBracketed(a) => a.args.iter().find_map(|a| match a {
            syn::GenericArgument::Type(t) => Some(t),
            _ => None,
        }),
        _ => None,
    }
}

/// Where an accessor's token(s) come from.
enum Source<'a> {
    /// A field dispatched through `TokenField` (a leaf or a nested set).
    Field(&'a syn::Field),
    /// A leaf field converted to registry kind `.1`.
    As(&'a syn::Field, syn::Type),
    /// A flattened set.
    Flatten(&'a syn::Field),
    /// A tone group (`ToneGroup<Shape>`).
    Tones(&'a syn::Field),
    /// A computed token.
    Computed(&'a Computed),
}

struct Entry<'a> {
    source: Source<'a>,
    /// What the accessor is called (the rename, else the field name).
    accessor: syn::Ident,
    vis: syn::Visibility,
    offset: TokenStream2,
    /// How many tone groups precede this entry in the set.
    tone_offset: TokenStream2,
    docs: Vec<&'a syn::Attribute>,
    app_background: bool,
}

/// A tone group's members all hold the same tokens, and only a formula says
/// what a computed token is for each.
fn check_tone_set(span: Span, fields: &Punctuated<syn::Field, syn::Token![,]>, attrs: &StructAttrs) -> syn::Result<()> {
    let Some(first) = fields.first() else {
        return Err(syn::Error::new(span, "a `tones` namespace needs a field: each one is a member of the group"));
    };
    let of = |ty: &syn::Type| quote!(#ty).to_string();
    for field in fields {
        if of(&field.ty) != of(&first.ty) {
            return Err(syn::Error::new(
                field.ty.span(),
                format!("every field of a `tones` namespace has the same type, `{}`", of(&first.ty).replace(' ', "")),
            ));
        }
        let fa = field_attrs(field)?;
        if fa.skip || fa.app_background || fa.flatten || fa.tones || fa.as_kind.is_some() {
            return Err(syn::Error::new(field.span(), "a field of a `tones` namespace is a member of the group; it takes only `rename`"));
        }
    }
    for c in &attrs.computed {
        if let ComputedFrom::Func(f) = &c.from {
            return Err(syn::Error::new(
                f.span(),
                "a computed token of a `tones` namespace is a formula every member has (`= \"darken(self.solid_bg, 10%)\"`)",
            ));
        }
    }
    Ok(())
}

pub(crate) fn derive(input: DeriveInput) -> syn::Result<TokenStream2> {
    let name = &input.ident;
    let vis = &input.vis;
    if !input.generics.params.is_empty() || input.generics.where_clause.is_some() {
        return Err(syn::Error::new(
            input.generics.span(),
            "#[derive(Tokens)] takes no generics: a token set's names are fixed at compile time",
        ));
    }
    let fields = match &input.data {
        Data::Struct(s) => match &s.fields {
            Fields::Named(f) => &f.named,
            Fields::Unit => {
                return Err(syn::Error::new(name.span(), "#[derive(Tokens)] needs named fields — each field is a token"))
            }
            Fields::Unnamed(f) => {
                return Err(syn::Error::new(f.span(), "#[derive(Tokens)] needs named fields — a token's name is its field name"))
            }
        },
        Data::Enum(e) => {
            return Err(syn::Error::new(
                e.enum_token.span,
                "#[derive(Tokens)] needs a struct: a theme assigns a value to EVERY token, an enum holds one variant",
            ))
        }
        Data::Union(u) => return Err(syn::Error::new(u.union_token.span, "#[derive(Tokens)] needs a struct")),
    };
    let attrs = struct_attrs(&input)?;

    if let Some(span) = attrs.tones {
        check_tone_set(span, fields, &attrs)?;
    }

    let rv = quote!(::runtime_vocabulary::tokens);
    let accessor_ty = format_ident!("{}Tokens", name);

    // The accessors, in declaration order (fields, then computed tokens),
    // each with its offset into this set's leaves: the sum of the
    // preceding entries' leaf counts.
    let mut entries: Vec<Entry> = Vec::new();
    let mut not_tokens = Vec::new();
    let mut running = quote!(0usize);
    let mut tones_running = quote!(0usize);
    let mut flatten_seen: Option<&syn::Field> = None;
    for field in fields {
        let fa = field_attrs(field)?;
        let ident = field.ident.as_ref().expect("named field");
        if fa.skip {
            let field = segments(&ident.to_string()).1;
            not_tokens.push(quote!(#rv::NotToken { field: #field, skip: true, within: &[] }));
            continue;
        }
        let ty = &field.ty;
        // A leaf's list is empty, whatever it converts to.
        let within = match (fa.tones, fa.as_kind.is_some() || attrs.as_kind.is_some()) {
            (true, _) => Some(quote!(<<#ty as #rv::ToneGroupField>::Shape as #rv::TokenField>::NOT_TOKENS)),
            (false, true) => None,
            (false, false) => Some(quote!(<#ty as #rv::TokenField>::NOT_TOKENS)),
        };
        if let Some(within) = within {
            let field = segments(&ident.to_string()).1;
            not_tokens.push(quote!(#rv::NotToken { field: #field, skip: false, within: #within }));
        }
        let accessor = match &fa.rename {
            Some(lit) => syn::Ident::new(&lit.value(), lit.span()),
            None => ident.clone(),
        };
        let source = if fa.flatten {
            if flatten_seen.is_some() {
                return Err(syn::Error::new(
                    field.span(),
                    "only one field can be `flatten`ed (its accessors are reached through `Deref`)",
                ));
            }
            flatten_seen = Some(field);
            Source::Flatten(field)
        } else if fa.tones {
            Source::Tones(field)
        } else if let Some(kind) = fa.as_kind.clone().or_else(|| attrs.as_kind.clone()) {
            Source::As(field, kind)
        } else {
            Source::Field(field)
        };
        let (count, tone_count) = match &source {
            Source::As(..) => (quote!(1usize), quote!(0usize)),
            Source::Tones(_) => (quote!(0usize), quote!(1usize)),
            _ => (quote!(<#ty as #rv::TokenField>::LEAF_COUNT), quote!(<#ty as #rv::TokenField>::TONE_GROUPS)),
        };
        entries.push(Entry {
            source,
            accessor,
            vis: field.vis.clone(),
            offset: running.clone(),
            tone_offset: tones_running.clone(),
            docs: field.attrs.iter().filter(|a| a.path().is_ident("doc")).collect(),
            app_background: fa.app_background,
        });
        running = quote!(#running + #count);
        tones_running = quote!(#tones_running + #tone_count);
    }
    // A tone set's computed tokens are its members', not the struct's.
    for c in attrs.computed.iter().filter(|_| attrs.tones.is_none()) {
        entries.push(Entry {
            source: Source::Computed(c),
            accessor: c.name.clone(),
            vis: syn::parse_quote!(pub),
            offset: running.clone(),
            tone_offset: tones_running.clone(),
            docs: Vec::new(),
            app_background: false,
        });
        running = quote!(#running + 1usize);
    }
    let leaf_count = running;
    let tone_groups = tones_running;

    // Accessor names are unique among this struct's own entries (a rename
    // or a computed token can collide with a field).
    for (i, e) in entries.iter().enumerate() {
        if entries[..i].iter().any(|p| p.accessor == e.accessor) {
            return Err(syn::Error::new(
                e.accessor.span(),
                format!("two accessors of this token set are both named `{}`", e.accessor),
            ));
        }
    }

    let backgrounds: Vec<&Entry> = entries.iter().filter(|e| e.app_background).collect();
    if backgrounds.len() > 1 {
        return Err(syn::Error::new(backgrounds[1].accessor.span(), "only one field can be the `app_background`"));
    }
    if let (Some(bg), None) = (backgrounds.first(), &attrs.default) {
        return Err(syn::Error::new(
            bg.accessor.span(),
            "`app_background` belongs on a field of the theme root — the struct with `#[tokens(default = …)]`",
        ));
    }

    let mut nodes = Vec::new();
    let mut slot_fields = Vec::new();
    let mut slot_inits = Vec::new();
    let mut methods = Vec::new();
    let mut collects = Vec::new();
    let mut tone_collects = Vec::new();
    let mut formula_collects = Vec::new();
    let mut tone_formula_collects = Vec::new();
    let mut tone_sets = Vec::new();
    let mut checks = Vec::new();
    let mut tone_shape_checks = Vec::new();
    let mut deref = TokenStream2::new();
    let mut embeds = TokenStream2::new();
    for e in &entries {
        let (acc, fvis, docs, offset, tone_offset) = (&e.accessor, &e.vis, &e.docs, &e.offset, &e.tone_offset);
        let (kebab, path) = segments(&acc.to_string());
        match &e.source {
            Source::Field(field) | Source::Flatten(field) => {
                let flatten = matches!(e.source, Source::Flatten(_));
                let (ident, ty) = (field.ident.as_ref().unwrap(), &field.ty);
                let (kebab, path) = if flatten { (String::new(), String::new()) } else { (kebab, path) };
                nodes.push(quote_spanned! {ty.span()=>
                    #rv::TokenNode {
                        name: #kebab,
                        path: #path,
                        kind: <#ty as #rv::TokenField>::KIND,
                        children: <#ty as #rv::TokenField>::NODES,
                        flatten: #flatten,
                        tones: false,
                    }
                });
                slot_fields.push(quote! { #(#docs)* #fvis #acc: <#ty as #rv::TokenField>::Slot<R>, });
                slot_inits.push(quote! { #acc: <#ty as #rv::TokenField>::slot::<R>(base.nested(#offset, #tone_offset)), });
                methods.push(quote! {
                    #(#docs)*
                    #[inline]
                    #fvis fn #acc(&self) -> <#ty as #rv::TokenField>::Read<R> {
                        <#ty as #rv::TokenField>::read::<R>(self.__base.nested(#offset, #tone_offset))
                    }
                });
                collects.push(quote! { #rv::TokenField::collect_values(&self.#ident, out); });
                tone_collects.push(quote! { #rv::TokenField::collect_tone_members(&self.#ident, out); });
                formula_collects.push(quote! { #rv::TokenField::collect_formulas(&self.#ident, at + #offset, out); });
                tone_formula_collects.push(quote! { #rv::TokenField::collect_tone_formulas(&self.#ident, out); });
                let set_name = if flatten { quote!(name) } else { quote!(&#rv::__join(name, #kebab)) };
                tone_sets.push(quote! {
                    if <#ty as #rv::TokenField>::KIND.is_none() {
                        <#ty as #rv::TokenField>::tone_sets(#set_name, out);
                    }
                });
                // A type that is neither a leaf nor a set fails here,
                // spanned on the field, with `TokenField`'s explanation.
                checks.push(quote_spanned! {ty.span()=> __is_token_field::<#ty>(); });
                if flatten {
                    embeds = quote! {
                        out.push(::core::any::TypeId::of::<#ty>());
                        <#ty as #rv::TokenField>::embedded_sets(out);
                    };
                    deref = quote! {
                        /// The flattened set's accessors are this set's too.
                        impl<R: #rv::TokenTheme> ::core::ops::Deref for #accessor_ty<R> {
                            type Target = <#ty as #rv::TokenField>::Slot<R>;
                            fn deref(&self) -> &Self::Target {
                                &self.#acc
                            }
                        }
                    };
                }
            }
            Source::As(field, kind) => {
                let (ident, ty) = (field.ident.as_ref().unwrap(), &field.ty);
                nodes.push(quote_spanned! {kind.span()=>
                    #rv::TokenNode {
                        name: #kebab,
                        path: #path,
                        kind: ::core::option::Option::Some(<#kind as #rv::TokenPrimitive>::KIND),
                        children: &[],
                        flatten: false,
                        tones: false,
                    }
                });
                slot_fields.push(quote! { #(#docs)* #fvis #acc: #rv::LeafSlot, });
                slot_inits.push(quote! { #acc: #rv::LeafSlot, });
                methods.push(quote! {
                    #(#docs)*
                    #[inline]
                    #fvis fn #acc(&self) -> ::runtime_vocabulary::glue::Tokenized<#kind> {
                        #rv::__read_leaf_at::<R, #kind>(self.__base.nested(#offset, 0))
                    }
                });
                collects.push(quote_spanned! {ty.span()=>
                    out.push(#rv::TokenPrimitive::into_token_value(
                        <#kind as ::core::convert::From<#ty>>::from(::core::clone::Clone::clone(&self.#ident)),
                    ));
                });
            }
            Source::Computed(c) => {
                let ty = &c.ty;
                nodes.push(quote_spanned! {ty.span()=>
                    #rv::TokenNode {
                        name: #kebab,
                        path: #path,
                        kind: <#ty as #rv::TokenField>::KIND,
                        children: &[],
                        flatten: false,
                        tones: false,
                    }
                });
                let doc = match &c.from {
                    ComputedFrom::Func(func) => format!("Computed token: `{}(&self)`.", quote!(#func).to_string().replace(' ', "")),
                    ComputedFrom::Formula(f) => format!("Computed token: `{f}`."),
                };
                slot_fields.push(quote! { #[doc = #doc] pub #acc: #rv::LeafSlot, });
                slot_inits.push(quote! { #acc: #rv::LeafSlot, });
                methods.push(quote! {
                    #[doc = #doc]
                    #[inline]
                    pub fn #acc(&self) -> ::runtime_vocabulary::glue::Tokenized<<#ty as #rv::TokenLeaf>::Value> {
                        #rv::__read_leaf_at::<R, <#ty as #rv::TokenLeaf>::Value>(self.__base.nested(#offset, 0))
                    }
                });
                match &c.from {
                    ComputedFrom::Func(func) => {
                        collects.push(quote_spanned! {func.span()=>
                            {
                                let value: #ty = #func(self);
                                out.push(#rv::TokenPrimitive::into_token_value(#rv::TokenLeaf::token_value(&value)));
                            }
                        });
                        checks.push(quote_spanned! {ty.span()=> __is_token_leaf::<#ty>(); });
                    }
                    ComputedFrom::Formula(f) => {
                        let f = f.to_rust();
                        collects.push(quote! { out.push(#rv::__unsettled()); });
                        formula_collects.push(quote! { out.push((at + #offset, #f)); });
                        checks.push(quote_spanned! {ty.span()=> __is_color::<#ty>(); });
                    }
                }
            }
            Source::Tones(field) => {
                let (ident, ty) = (field.ident.as_ref().unwrap(), &field.ty);
                let shape = quote_spanned! {ty.span()=> <#ty as #rv::ToneGroupField>::Shape };
                nodes.push(quote_spanned! {ty.span()=>
                    #rv::TokenNode {
                        name: #kebab,
                        path: #path,
                        kind: ::core::option::Option::None,
                        children: <#shape as #rv::TokenField>::NODES,
                        flatten: false,
                        tones: true,
                    }
                });
                slot_fields.push(quote! { #(#docs)* #fvis #acc: #rv::LeafSlot, });
                slot_inits.push(quote! { #acc: #rv::LeafSlot, });
                methods.push(quote! {
                    #(#docs)*
                    #[inline]
                    #fvis fn #acc(&self, tone: impl #rv::ToneKey) -> <#shape as #rv::TokenField>::Slot<R> {
                        #rv::__tone::<R, #shape>(self.__base, #tone_offset, #rv::ToneKey::tone_key(&tone))
                    }
                });
                tone_collects.push(quote! { #rv::ToneGroupField::collect_members(&self.#ident, out); });
                tone_formula_collects.push(quote! { #rv::ToneGroupField::collect_formulas(&self.#ident, out); });
                // The shape must be a SET with no tone group of its own: a
                // tone member's accessors carry one member, not a nested
                // group.
                checks.push(quote_spanned! {ty.span()=> __is_tone_group::<#ty>(); });
                tone_shape_checks.push(quote_spanned! {ty.span()=>
                    const _: () = {
                        if <#shape as #rv::TokenField>::KIND.is_some() {
                            panic!("a `tones` group's shape is a token SET (a `#[derive(Tokens)]` struct), not a leaf");
                        }
                        if <#shape as #rv::TokenField>::TONE_GROUPS != 0 {
                            panic!("a `tones` group's shape cannot hold a tone group of its own");
                        }
                    };
                });
            }
        }
    }

    if attrs.tones.is_some() {
        let members = entries.iter().map(|e| segments(&e.accessor.to_string()).0);
        let shape = &fields.first().expect("checked: a member").ty;
        let computed = attrs.computed.iter().map(|c| {
            let ComputedFrom::Formula(f) = &c.from else { unreachable!("checked: a formula") };
            let ty = &c.ty;
            checks.push(quote_spanned! {ty.span()=> __is_color::<#ty>(); });
            let (token, f) = (segments(&c.name.to_string()).0, f.to_rust());
            quote!((#token, #f))
        });
        let also = match &attrs.also {
            Some(also) => {
                let also = runtime_macros_declarative::formula::kebab(&also.value());
                quote!(::core::option::Option::Some(#also))
            }
            None => quote!(::core::option::Option::None),
        };
        tone_sets = vec![quote! {
            out.push(#rv::ToneSet {
                name: ::std::string::String::from(name),
                members: &[#(#members),*],
                shape: <#shape as #rv::TokenField>::NODES,
                computed: &[#(#computed),*],
                also: #also,
            });
        }];
    }

    // A flattened field must be a SET, and no accessor of ours may hide one
    // of its own.
    let flatten_checks = flatten_seen.map(|field| {
        let ty = &field.ty;
        let own: Vec<String> = entries
            .iter()
            .filter(|e| !matches!(e.source, Source::Flatten(_)))
            .map(|e| segments(&e.accessor.to_string()).1)
            .collect();
        quote_spanned! {ty.span()=>
            const _: () = {
                if <#ty as #rv::TokenField>::KIND.is_some() {
                    panic!("`flatten` embeds a token SET (a `#[derive(Tokens)]` struct), not a leaf");
                }
                #rv::__assert_no_shadow(&[#(#own),*], <#ty as #rv::TokenField>::NODES);
            };
        }
    });

    let accessor_doc = format!(
        "The token accessors of [`{name}`]: what a `stylesheet!` block binding is for a sheet \
         declared over a theme containing it. A leaf is read by calling it (`t.surface()`); a \
         nested set is reached through its field (`t.accent.soft_bg()`)."
    );
    let debug_name = accessor_ty.to_string();

    let mut out = quote! {
        #[doc = #accessor_doc]
        #vis struct #accessor_ty<R: #rv::TokenTheme> {
            #[doc(hidden)]
            __base: #rv::TokenBase,
            #[doc(hidden)]
            __root: ::core::marker::PhantomData<fn() -> R>,
            #(#slot_fields)*
        }

        impl<R: #rv::TokenTheme> #accessor_ty<R> {
            #(#methods)*
        }

        #deref

        impl<R: #rv::TokenTheme> ::core::clone::Clone for #accessor_ty<R> {
            fn clone(&self) -> Self {
                *self
            }
        }

        impl<R: #rv::TokenTheme> ::core::marker::Copy for #accessor_ty<R> {}

        impl<R: #rv::TokenTheme> ::core::fmt::Debug for #accessor_ty<R> {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.debug_struct(#debug_name).finish_non_exhaustive()
            }
        }

        impl<R: #rv::TokenTheme> ::core::default::Default for #accessor_ty<R> {
            /// The accessors of a theme ROOT (its tokens start at index 0).
            fn default() -> Self {
                <#name as #rv::TokenField>::slot::<R>(#rv::TokenBase::ROOT)
            }
        }

        impl #rv::TokenField for #name {
            const LEAF_COUNT: usize = #leaf_count;
            const KIND: ::core::option::Option<&'static str> = ::core::option::Option::None;
            const NODES: &'static [#rv::TokenNode] = &[#(#nodes),*];
            const TONE_GROUPS: usize = #tone_groups;
            const NOT_TOKENS: &'static [#rv::NotToken] = &[#(#not_tokens),*];
            type Read<R: #rv::TokenTheme> = #accessor_ty<R>;
            type Slot<R: #rv::TokenTheme> = #accessor_ty<R>;

            fn read<R: #rv::TokenTheme>(base: #rv::TokenBase) -> #accessor_ty<R> {
                <Self as #rv::TokenField>::slot::<R>(base)
            }

            fn slot<R: #rv::TokenTheme>(base: #rv::TokenBase) -> #accessor_ty<R> {
                #accessor_ty {
                    __base: base,
                    __root: ::core::marker::PhantomData,
                    #(#slot_inits)*
                }
            }

            fn collect_values(&self, out: &mut ::std::vec::Vec<::runtime_vocabulary::glue::TokenValue>) {
                #(#collects)*
            }

            fn embedded_sets(out: &mut ::std::vec::Vec<::core::any::TypeId>) {
                let _ = &out;
                #embeds
            }

            fn collect_tone_members(&self, out: &mut ::std::vec::Vec<#rv::ToneMembers>) {
                let _ = &out;
                #(#tone_collects)*
            }

            fn collect_formulas(&self, at: usize, out: &mut ::std::vec::Vec<(usize, &'static #rv::Formula)>) {
                let _ = (at, &out);
                #(#formula_collects)*
            }

            fn collect_tone_formulas(&self, out: &mut ::std::vec::Vec<#rv::ToneFormulas>) {
                let _ = &out;
                #(#tone_formula_collects)*
            }

            fn tone_sets(name: &str, out: &mut ::std::vec::Vec<#rv::ToneSet>) {
                let _ = (name, &out);
                #(#tone_sets)*
            }
        }

        impl #rv::Tokens for #name {}

        const _: () = {
            #[allow(dead_code)]
            fn __is_token_field<T: #rv::TokenField + ?Sized>() {}
            #[allow(dead_code)]
            fn __is_token_leaf<T: #rv::TokenLeaf>() {}
            #[allow(dead_code)]
            fn __is_tone_group<T: #rv::ToneGroupField>() {}
            #[allow(dead_code)]
            fn __is_color<T: #rv::__IsColor>() {}
            #[allow(dead_code)]
            fn __check() {
                #(#checks)*
            }
        };

        #flatten_checks

        #(#tone_shape_checks)*
    };

    if let Some(default) = &attrs.default {
        let prefix = attrs.prefix.as_ref().map(LitStr::value).unwrap_or_default();
        let vocabulary = attrs.vocabulary.as_ref().map(LitStr::value).unwrap_or_else(|| name.to_string());
        let app_background = match backgrounds.first() {
            Some(bg) => {
                let offset = &bg.offset;
                quote!(::core::option::Option::Some(#offset))
            }
            None => quote!(::core::option::Option::None),
        };
        let background_check = backgrounds.first().map(|bg| {
            let (value_ty, span) = match &bg.source {
                Source::Field(f) => {
                    let ty = &f.ty;
                    (quote!(<#ty as #rv::TokenLeaf>::Value), ty.span())
                }
                Source::As(_, kind) => (quote!(#kind), kind.span()),
                Source::Flatten(_) | Source::Computed(_) | Source::Tones(_) => unreachable!("rejected by field_attrs"),
            };
            quote_spanned! {span=>
                const _: () = {
                    fn __is_color<T: ::runtime_vocabulary::tokens::__IsColor>() {}
                    #[allow(dead_code)]
                    fn __check() { __is_color::<#value_ty>(); }
                };
            }
        });
        let table = |path: bool| {
            quote! {{
                const NODES: &[#rv::TokenNode] = <#name as #rv::TokenField>::NODES;
                const LEN: usize = #rv::__table_len(NODES, #prefix, #path);
                const COUNT: usize = <#name as #rv::TokenField>::LEAF_COUNT;
                const TABLE: ([u8; LEN], [usize; COUNT]) = #rv::__table(NODES, #prefix, #path);
                const STRS: [&str; COUNT] = #rv::__split(&TABLE.0, &TABLE.1);
                &STRS
            }}
        };
        let names = table(false);
        let paths = table(true);
        out.extend(quote_spanned! {Span::call_site()=>
            impl #rv::TokenTheme for #name {
                const NAMES: &'static [&'static str] = #names;
                const PATHS: &'static [&'static str] = #paths;
                const APP_BACKGROUND: ::core::option::Option<usize> = #app_background;
                const NAME: &'static str = #vocabulary;
                const PREFIX: &'static str = #prefix;
                fn default_theme() -> Self {
                    #default()
                }
            }

            impl ::runtime_vocabulary::glue::TokenVocabulary for #name {
                type Tokens = #accessor_ty<#name>;
            }

            // Evaluated here so a name collision fails at the theme's
            // definition rather than at its first use.
            const _: () = #rv::__assert_unique(<#name as #rv::TokenTheme>::NAMES);

            #background_check

            ::runtime_vocabulary::register_style_token_set!(#name);
        });
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expand(src: &str) -> Result<String, String> {
        let input: DeriveInput = syn::parse_str(src).unwrap();
        derive(input).map(|t| t.to_string()).map_err(|e| e.to_string())
    }

    #[test]
    fn a_field_yields_a_kebab_name_segment_and_its_accessor_path() {
        let out = expand("struct Swatch { soft_bg: Color, r#type: Color }").unwrap();
        assert!(out.contains("name : \"soft-bg\""), "{out}");
        assert!(out.contains("path : \"soft_bg\""), "{out}");
        assert!(out.contains("name : \"type\""), "raw identifiers drop `r#`: {out}");
        assert!(out.contains("fn soft_bg (& self)"), "{out}");
    }

    /// A field's doc comment documents both its accessor method and its
    /// accessor field.
    #[test]
    fn field_docs_carry_onto_the_accessors() {
        let out = expand("struct Swatch { /// Tinted background.\n soft_bg: Color }").unwrap();
        assert_eq!(out.matches("doc = \" Tinted background.\"").count(), 2, "{out}");
    }

    #[test]
    fn a_shape_without_default_is_not_a_theme() {
        let out = expand("struct Swatch { a: Color }").unwrap();
        assert!(!out.contains("TokenTheme for Swatch"), "{out}");
        assert!(!out.contains("TokenVocabulary"), "{out}");
        assert!(!out.contains("register_style_token_set"), "{out}");
    }

    #[test]
    fn a_theme_gets_names_vocabulary_and_catalog() {
        let out = expand("#[tokens(default = light, prefix = \"app\")] struct App { a: Color }").unwrap();
        assert!(out.contains("TokenTheme for App"), "{out}");
        assert!(out.contains("TokenVocabulary for App"), "{out}");
        assert!(out.contains("register_style_token_set ! (App)"), "{out}");
        assert!(out.contains("\"app\""), "the prefix reaches the name table: {out}");
        assert!(out.contains("light ()"), "the default fn is called: {out}");
        assert!(out.contains("const NAME : & 'static str = \"App\""), "{out}");
    }

    #[test]
    fn vocabulary_names_the_catalog_entry() {
        let out = expand("#[tokens(default = light, vocabulary = \"IdeaThemeRef\")] struct T { a: Color }").unwrap();
        assert!(out.contains("const NAME : & 'static str = \"IdeaThemeRef\""), "{out}");
    }

    #[test]
    fn rename_changes_the_accessor_and_the_name_segment() {
        let out = expand("struct T { #[tokens(rename = \"color\")] colors: Colors }").unwrap();
        assert!(out.contains("name : \"color\""), "{out}");
        assert!(out.contains("fn color (& self)"), "{out}");
        assert!(out.contains("& self . colors"), "values still read the real field: {out}");
        assert!(!out.contains("fn colors"), "{out}");
    }

    #[test]
    fn as_installs_a_field_as_another_kind() {
        let out = expand("#[tokens(as = Length)] struct Spacing { md: f32 }").unwrap();
        assert!(out.contains("< Length as :: runtime_vocabulary :: tokens :: TokenPrimitive > :: KIND"), "{out}");
        assert!(out.contains("Tokenized < Length >"), "{out}");
        assert!(out.contains(":: core :: convert :: From < f32 >"), "{out}");
    }

    #[test]
    fn computed_tokens_follow_the_fields() {
        let out = expand("#[tokens(computed(pill: Length = radius_pill))] struct Radius { sm: f32 }").unwrap();
        assert!(out.contains("name : \"pill\""), "{out}");
        assert!(out.contains("radius_pill (self)"), "{out}");
        assert!(out.find("name : \"sm\"").unwrap() < out.find("name : \"pill\"").unwrap(), "{out}");
    }

    #[test]
    fn flatten_derefs_to_the_embedded_set() {
        let out = expand("struct T { own: Color, #[tokens(flatten)] base: Base }").unwrap();
        assert!(out.contains("flatten : true"), "{out}");
        assert!(out.contains("Deref for TTokens"), "{out}");
        assert!(out.contains("__assert_no_shadow (& [\"own\"]"), "{out}");
    }

    #[test]
    fn skipped_fields_have_no_accessor() {
        let out = expand("struct T { a: Color, #[tokens(skip)] font: FontFamily }").unwrap();
        assert!(!out.contains("fn font"), "{out}");
        assert!(!out.contains("FontFamily as"), "{out}");
    }

    /// A `tones` field is a tone group: no static node leaves, an accessor
    /// that takes a tone key, and its members collected for install.
    #[test]
    fn tones_makes_a_keyed_accessor_and_collects_members() {
        let out = expand("struct T { a: Color, #[tokens(tones)] intent: ToneGroup<Intent> }").unwrap();
        assert!(out.contains("tones : true"), "{out}");
        assert!(out.contains("fn intent (& self , tone : impl :: runtime_vocabulary :: tokens :: ToneKey)"), "{out}");
        assert!(out.contains("__tone :: < R , < ToneGroup < Intent > as :: runtime_vocabulary :: tokens :: ToneGroupField > :: Shape >"), "{out}");
        assert!(out.contains("ToneGroupField :: collect_members (& self . intent , out)"), "{out}");
        assert!(out.contains("TONE_GROUPS != 0"), "a shape holding a group is refused: {out}");
    }

    /// A computed formula is a leaf like a computed function's, waiting for
    /// the theme's other values.
    #[test]
    fn a_computed_formula_waits_for_the_other_values() {
        let out = expand("#[tokens(computed(strong: Color = \"mix(self.border, black, 10%)\"))] struct T { border: Color }").unwrap();
        assert!(out.contains("__unsettled ()"), "{out}");
        assert!(out.contains("Formula :: Own (\"border\")"), "{out}");
        assert!(out.contains("fn strong (& self)"), "{out}");
    }

    /// A namespace marked `tones` keeps its accessors and names its members;
    /// a computed token there is the members', with no accessor.
    #[test]
    fn a_tones_namespace_names_its_members() {
        let out = expand(
            "#[tokens(tones, also = \"intent\", computed(soft_hover: Color = \"darken(self.soft_bg, 10%)\"))] \
             struct Hues { red: Swatch, deep_blue: Swatch }",
        )
        .unwrap();
        assert!(out.contains("members : & [\"red\" , \"deep-blue\"]"), "{out}");
        assert!(out.contains("also : :: core :: option :: Option :: Some (\"intent\")"), "{out}");
        assert!(out.contains("(\"soft-hover\" , &"), "{out}");
        assert!(out.contains("fn deep_blue (& self)") && !out.contains("fn soft_hover"), "{out}");
    }

    /// The tone-group count after a group shifts later accessors' group
    /// offset, not their leaf offset.
    #[test]
    fn a_tone_group_counts_groups_not_leaves() {
        let out = expand("struct T { #[tokens(tones)] intent: ToneGroup<Intent>, b: Color }").unwrap();
        assert!(out.contains("const TONE_GROUPS : usize = 0usize + 1usize + < Color"), "{out}");
        assert!(out.contains("const LEAF_COUNT : usize = 0usize + 0usize + < Color"), "{out}");
    }

    #[test]
    fn rejects_what_cannot_be_a_token_set() {
        for (src, msg) in [
            ("enum E { A }", "needs a struct"),
            ("struct T(Color);", "named fields"),
            ("struct T;", "named fields"),
            ("struct T<C> { a: C }", "no generics"),
            ("#[tokens(prefix = \"x\")] struct T { a: Color }", "add `default"),
            ("#[tokens(vocabulary = \"X\")] struct T { a: Color }", "add `default"),
            ("#[tokens(default = f, prefix = \"Bad_Prefix\")] struct T { a: Color }", "kebab"),
            ("#[tokens(bogus)] struct T { a: Color }", "unknown `tokens` attribute"),
            ("struct T { #[tokens(app_background)] a: Color }", "theme root"),
            (
                "#[tokens(default = f)] struct T { #[tokens(app_background)] a: Color, #[tokens(app_background)] b: Color }",
                "only one field",
            ),
            ("struct T { #[tokens(flatten)] a: A, #[tokens(flatten)] b: B }", "only one field can be `flatten`ed"),
            ("struct T { #[tokens(flatten, rename = \"x\")] a: A }", "takes no `rename`"),
            ("struct T { #[tokens(rename = \"a-b\")] a: A }", "plain identifier"),
            ("struct T { #[tokens(rename = \"b\")] a: Color, b: Color }", "both named `b`"),
            ("#[tokens(computed(a: Length = f))] struct T { a: Color }", "both named `a`"),
            ("struct T { #[tokens(skip, as = Length)] a: f32 }", "no other `tokens` attribute"),
            ("struct T { #[tokens(skip, tones)] a: ToneGroup<I> }", "no other `tokens` attribute"),
            ("struct T { #[tokens(tones, flatten)] a: ToneGroup<I> }", "takes no `flatten`"),
            ("struct T { #[tokens(tones, as = Color)] a: ToneGroup<I> }", "takes no `flatten`, `as`"),
            ("#[tokens(tones)] struct T { a: I, b: J }", "the same type, `I`"),
            ("#[tokens(tones)] struct T {}", "needs a field"),
            ("#[tokens(tones)] struct T { #[tokens(skip)] a: I }", "takes only `rename`"),
            ("#[tokens(tones, computed(x: Color = f))] struct T { a: I }", "a formula every member has"),
            ("#[tokens(tones, default = f)] struct T { a: I }", "without `default`"),
            ("#[tokens(also = \"intent\")] struct T { a: I }", "add `tones`"),
            ("#[tokens(computed(x: Color = \"saturate(self.a, 1%)\"))] struct T { a: Color }", "isn't a formula's function"),
        ] {
            let err = expand(src).expect_err(src);
            assert!(err.contains(msg), "`{src}` → {err}");
        }
    }
}
