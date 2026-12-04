//! Finds every top-level `pub fn` in a Rust file and describes it in the type core.
//!
//! Parsing uses `syn`, the parser the Rust ecosystem itself uses. A function whose types Antweft
//! can't carry yet is skipped with a reason and the line it's on; the rest carries on. A comment
//! `// antweft: skip` (or `/// antweft: skip`) right above a function hides it.
//!
//! Records and enums are the file's own top-level `pub struct`s and fieldless `pub enum`s,
//! resolved by name when a function uses them.

use antweft_core::{
    Class, Enum, Field, Function, Lang, Method, Module, Param, Receiver, Record, Skipped, Type, Variant,
};
use quote::ToTokens;
use std::collections::HashMap;
use std::path::Path;
use syn::ext::IdentExt;
use syn::spanned::Spanned;
use syn::{FnArg, GenericArgument, Item, ItemFn, Pat, PathArguments, ReturnType, Signature, Visibility};

/// The file couldn't be parsed as Rust. `antweft run` shows the compiler's full message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanError {
    pub line: usize,
    /// 1-based.
    pub column: usize,
    pub message: String,
}

/// What a Rust file does across the C ABI: the C functions its
/// `extern "C"` blocks declare, and the functions it exports with `#[no_mangle] pub extern "C"`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CAbi {
    pub imports: Vec<String>,
    pub exports: Vec<String>,
}

/// The file's C-ABI imports and exports; empty when it doesn't parse (the scan reports that).
pub fn c_abi(source: &str) -> CAbi {
    let Ok(file) = syn::parse_file(source) else {
        return CAbi::default();
    };
    let is_c = |abi: &syn::Abi| abi.name.as_ref().is_none_or(|n| n.value() == "C");
    let mut out = CAbi::default();
    for item in &file.items {
        match item {
            Item::ForeignMod(m) if is_c(&m.abi) => {
                for i in &m.items {
                    if let syn::ForeignItem::Fn(f) = i {
                        out.imports.push(f.sig.ident.to_string());
                    }
                }
            }
            Item::Fn(f)
                if matches!(f.vis, Visibility::Public(_))
                    && f.sig.abi.as_ref().is_some_and(is_c)
                    && f.attrs.iter().any(no_mangle) =>
            {
                out.exports.push(f.sig.ident.to_string());
            }
            _ => {}
        }
    }
    out
}

/// `pub extern "C" fn free_report(ptr: *mut Report)` (named like a destructor, one `*mut T`
/// parameter, no result): the `T` it frees.
fn raw_destructor_of(f: &ItemFn) -> Option<String> {
    let name = f.sig.ident.to_string();
    let destructor = ["free", "release", "destroy", "dispose", "drop"]
        .iter()
        .any(|w| name.contains(w));
    if !destructor || !matches!(f.vis, Visibility::Public(_)) || !matches!(f.sig.output, ReturnType::Default)
    {
        return None;
    }
    let [FnArg::Typed(p)] = f.sig.inputs.iter().collect::<Vec<_>>()[..] else {
        return None;
    };
    let syn::Type::Ptr(ptr) = &*p.ty else { return None };
    ptr.mutability?;
    let syn::Type::Path(t) = &*ptr.elem else {
        return None;
    };
    Some(t.path.get_ident()?.to_string())
}

/// `#[no_mangle]`, or Rust 2024's `#[unsafe(no_mangle)]`.
fn no_mangle(a: &syn::Attribute) -> bool {
    if a.path().is_ident("no_mangle") {
        return true;
    }
    a.path().is_ident("unsafe") && a.parse_args::<syn::Path>().is_ok_and(|p| p.is_ident("no_mangle"))
}

/// Scan one Rust source file that will become the Python module `module`.
pub fn scan(module: &str, path: &Path, source: &str) -> Result<Module, ScanError> {
    // `// antweft: edition = "2021"`: only real editions.
    if let Some((line, e)) = antweft_core::chosen_edition(source)
        && !antweft_core::EDITIONS.contains(&e.as_str())
    {
        return Err(ScanError {
            line,
            column: 1,
            message: format!(
                "`antweft: edition` must be one of {}, not `{e}`",
                antweft_core::EDITIONS.join(", ")
            ),
        });
    }
    let file = syn::parse_file(source).map_err(|e| {
        let at = e.span().start();
        ScanError {
            line: at.line,
            column: at.column + 1,
            message: e.to_string(),
        }
    })?;
    let lines: Vec<&str> = source.lines().collect();
    let cx = Types::collect(&file.items);
    // `pub trait`s declared here: their impls for this file's classes add methods.
    let pub_traits: Vec<String> = file
        .items
        .iter()
        .filter_map(|it| match it {
            Item::Trait(t) if matches!(t.vis, Visibility::Public(_)) && t.generics.params.is_empty() => {
                Some(t.ident.to_string())
            }
            _ => None,
        })
        .collect();
    let mut out = Module {
        go_package: None,
        classes: Vec::new(),
        name: module.to_string(),
        lang: Lang::Rust,
        path: path.to_path_buf(),
        functions: Vec::new(),
        skipped: Vec::new(),
        cargo: None,
        go_mod: None,
        c_lib: None,
    };
    for item in &file.items {
        match item {
            Item::Fn(f) if matches!(f.vis, Visibility::Public(_)) => {
                if marked(f, &lines, "skip") {
                    continue;
                }
                // A raw-pointer type's destructor: Python closes the object with it.
                if let Some(t) =
                    raw_destructor_of(f).filter(|t| cx.raw_classes.get(t) == Some(&f.sig.ident.to_string()))
                {
                    let FnArg::Typed(p) = &f.sig.inputs[0] else {
                        unreachable!()
                    };
                    let pname = match &*p.pat {
                        Pat::Ident(i) => i.ident.to_string(),
                        _ => "ptr".to_string(),
                    };
                    let param = Param::new(
                        pname,
                        Type::Option {
                            some: Box::new(Type::Object {
                                name: t.clone(),
                                mutable: true,
                            }),
                        },
                        pretty(&p.ty),
                    );
                    let line = f.sig.ident.span().start().line;
                    let mut func = Function::new(f.sig.ident.to_string(), vec![param], None, None, line);
                    func.closes = Some(t.clone());
                    out.functions.push(func);
                    let class_line = match cx.items.get(&t) {
                        Some(TypeItem::Struct(st)) => st.ident.span().start().line,
                        _ => line,
                    };
                    out.classes.push(antweft_core::Class {
                        file: None,
                        name: t,
                        line: class_line,
                        constructor: None,
                        methods: Vec::new(),
                        statics: Vec::new(),
                        drop: Some(f.sig.ident.to_string()),
                    });
                    continue;
                }
                // A generic function with `antweft: instantiate <i64>, <f64>`: one function per
                // listed set of types, `largest_i64` calling `largest::<i64>`.
                if let Some(list) = annotation(&f.attrs, &f.vis, &lines, "instantiate")
                    && !f.sig.generics.params.is_empty()
                {
                    match instantiations(f, &list) {
                        Ok(copies) => {
                            for (copy, call) in copies {
                                match function(&copy, &cx) {
                                    Ok(mut func) => {
                                        func.native_name = Some(call);
                                        func.apply_gil_marks(
                                            marked(f, &lines, "keep-gil"),
                                            marked(f, &lines, "release-gil"),
                                        );
                                        out.functions.push(func)
                                    }
                                    Err(skip) => out.skipped.push(skip),
                                }
                            }
                        }
                        Err(why) => out.skipped.push(skip(
                            &f.sig.ident.to_string(),
                            f.sig.ident.span().start().line,
                            why,
                            Some("write it as `// antweft: instantiate <i64>, <f64>`: one `<...>` per set of types"),
                        )),
                    }
                    continue;
                }
                match function(f, &cx) {
                    Ok(mut func) => {
                        func.apply_gil_marks(marked(f, &lines, "keep-gil"), marked(f, &lines, "release-gil"));
                        out.functions.push(func)
                    }
                    Err(skip) => out.skipped.push(skip),
                }
            }
            Item::Mod(m) => nested_module(m, &mut out.skipped),
            Item::Impl(i) => impl_block(i, &cx, &lines, &mut out, &pub_traits),
            _ => {}
        }
    }
    Ok(out)
}

/// `// antweft: <marker>` in the comment lines just above the function, or in its doc comment:
/// `skip`, `keep-gil` and `release-gil`.
fn marked(f: &ItemFn, lines: &[&str], marker: &str) -> bool {
    marked_item(&f.attrs, &f.vis, lines, marker)
}

/// [`marked`] for any item: functions and methods.
fn marked_item(attrs: &[syn::Attribute], vis: &Visibility, lines: &[&str], marker: &str) -> bool {
    let needle = format!("antweft: {marker}");
    let has = |text: &str| {
        text.match_indices(&needle).any(|(i, _)| {
            // `antweft: skip` mustn't match `antweft: skipped`, nor `keep-gil` match `keep-gilt`.
            !text[i + needle.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '-' || c == '_')
        })
    };
    let in_doc = attrs
        .iter()
        .any(|a| a.path().is_ident("doc") && has(&a.to_token_stream().to_string()));
    // The item starts at its first attribute, or at `pub`; the comment block is the `//` lines
    // directly above it.
    let start = attrs
        .first()
        .map(|a| a.pound_token.span.start().line)
        .unwrap_or_else(|| vis.span().start().line);
    let above = lines[..start.saturating_sub(1).min(lines.len())]
        .iter()
        .rev()
        .map(|l| l.trim_start())
        .take_while(|l| l.starts_with("//"))
        .any(has);
    in_doc || above
}

/// `T` for `impl Iterator<Item = T>` (or `impl ExactSizeIterator`, `DoubleEndedIterator`).
fn iterator_item(ty: &syn::Type) -> Option<syn::Type> {
    let syn::Type::ImplTrait(t) = ty else { return None };
    t.bounds.iter().find_map(|b| {
        let syn::TypeParamBound::Trait(tb) = b else {
            return None;
        };
        let seg = tb.path.segments.last()?;
        if !matches!(
            seg.ident.to_string().as_str(),
            "Iterator" | "ExactSizeIterator" | "DoubleEndedIterator"
        ) {
            return None;
        }
        let PathArguments::AngleBracketed(a) = &seg.arguments else {
            return None;
        };
        a.args.iter().find_map(|g| match g {
            GenericArgument::AssocType(at) if at.ident == "Item" => Some(at.ty.clone()),
            _ => None,
        })
    })
}

/// The text after `antweft: <key>` in the comment lines above an item, or its doc comment.
fn annotation(attrs: &[syn::Attribute], vis: &Visibility, lines: &[&str], key: &str) -> Option<String> {
    let needle = format!("antweft: {key}");
    let after = |text: &str| {
        text.find(&needle).map(|i| {
            text[i + needle.len()..]
                .trim()
                .trim_end_matches('"')
                .trim()
                .to_string()
        })
    };
    let start = attrs
        .first()
        .map(|a| a.pound_token.span.start().line)
        .unwrap_or_else(|| vis.span().start().line);
    let above = lines[..start.saturating_sub(1).min(lines.len())]
        .iter()
        .rev()
        .map(|l| l.trim_start())
        .take_while(|l| l.starts_with("//"))
        .find_map(after);
    // Or a plain `//` line among its attributes (between a doc comment and the item).
    let end = vis.span().start().line;
    let among = (start..end.max(start))
        .filter_map(|l| lines.get(l.saturating_sub(1)))
        .map(|l| l.trim_start())
        .filter(|l| l.starts_with("//") && !l.starts_with("///"))
        .find_map(after);
    above.or(among).or_else(|| {
        attrs
            .iter()
            .filter(|a| a.path().is_ident("doc"))
            .find_map(|a| after(&a.to_token_stream().to_string()))
    })
}

/// A generic function's copies for `list` (`<i64>, <f64>` or `<i64, String>`): each with the
/// types put in for its type parameters and a name with them (`largest_i64`), and the call the
/// shim makes (`largest::<i64>`).
fn instantiations(f: &ItemFn, list: &str) -> Result<Vec<(ItemFn, String)>, String> {
    use syn::visit_mut::VisitMut;
    struct Put<'a>(&'a HashMap<String, syn::Type>);
    impl VisitMut for Put<'_> {
        fn visit_type_mut(&mut self, t: &mut syn::Type) {
            if let syn::Type::Path(p) = t
                && p.qself.is_none()
                && let Some(id) = p.path.get_ident()
                && let Some(to) = self.0.get(&id.to_string())
            {
                *t = to.clone();
                return;
            }
            syn::visit_mut::visit_type_mut(self, t);
        }
    }
    let params: Vec<String> = f
        .sig
        .generics
        .type_params()
        .map(|p| p.ident.to_string())
        .collect();
    let mut out = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    let mut sets = Vec::new();
    for (i, c) in list.char_indices() {
        match c {
            '<' => depth += 1,
            '>' => depth -= 1,
            ',' if depth == 0 => {
                sets.push(&list[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    sets.push(&list[start..]);
    for set in sets.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        let inner = set
            .strip_prefix('<')
            .and_then(|s| s.strip_suffix('>'))
            .unwrap_or(set);
        let tys: syn::punctuated::Punctuated<syn::Type, syn::Token![,]> =
            syn::parse::Parser::parse_str(syn::punctuated::Punctuated::parse_terminated, inner)
                .map_err(|e| format!("`antweft: instantiate {set}` isn't a list of types: {e}"))?;
        if tys.len() != params.len() {
            return Err(format!(
                "`antweft: instantiate {set}` gives {} type(s), but the function has {} type parameter(s)",
                tys.len(),
                params.len()
            ));
        }
        let map: HashMap<String, syn::Type> = params.iter().cloned().zip(tys.iter().cloned()).collect();
        let mut copy = f.clone();
        copy.sig.generics = syn::Generics::default();
        Put(&map).visit_signature_mut(&mut copy.sig);
        let suffix: String = tys
            .iter()
            .map(|t| {
                t.to_token_stream()
                    .to_string()
                    .chars()
                    .map(|c| {
                        if c.is_alphanumeric() {
                            c.to_ascii_lowercase()
                        } else {
                            '_'
                        }
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("_");
        let suffix = suffix
            .split('_')
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join("_");
        let name = f.sig.ident.unraw().to_string();
        copy.sig.ident = syn::Ident::new(&format!("{name}_{suffix}"), f.sig.ident.span());
        let call = format!(
            "{name}::<{}>",
            tys.iter()
                .map(|t| t.to_token_stream().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        );
        out.push((copy, call));
    }
    Ok(out)
}

fn skip(name: &str, line: usize, reason: impl Into<String>, hint: Option<&str>) -> Skipped {
    Skipped {
        name: name.to_string(),
        line,
        reason: reason.into(),
        hint: hint.map(str::to_string),
        file: None,
    }
}

fn function(f: &ItemFn, cx: &Types) -> Result<Function, Skipped> {
    signature(&f.sig, &f.attrs, cx, false)
}

/// A function or method signature in the type core. `method`: a leading `self` is the
/// receiver, read by the caller, not a parameter.
fn signature(
    sig: &Signature,
    attrs: &[syn::Attribute],
    cx: &Types,
    method: bool,
) -> Result<Function, Skipped> {
    // `r#type` is the function `type`: the raw prefix is Rust syntax, not part of the name.
    let name = sig.ident.unraw().to_string();
    let line = sig.ident.span().start().line;
    signature_problem(attrs, sig).map_or(Ok(()), |(reason, hint)| Err(skip(&name, line, reason, hint)))?;

    let mut params = Vec::new();
    let inputs: Vec<&FnArg> = sig.inputs.iter().collect();
    let mut length_of_previous = false;
    for (i, arg) in sig.inputs.iter().enumerate() {
        // The `usize` after a raw pointer is that pointer's length.
        if std::mem::take(&mut length_of_previous) {
            continue;
        }
        let FnArg::Typed(pt) = arg else {
            if method && i == 0 {
                continue;
            }
            return Err(skip(&name, line, "takes `self`", None));
        };
        let pname = match &*pt.pat {
            Pat::Ident(p) if p.subpat.is_none() => p.ident.unraw().to_string(),
            Pat::Wild(_) => format!("arg{i}"),
            other => {
                return Err(skip(
                    &name,
                    line,
                    format!("parameter `{}` uses a pattern", pretty(other)),
                    Some("take a plain `name: Type` parameter and destructure it inside the function"),
                ));
            }
        };
        if let Some(ty) = raw_pair(&pt.ty, inputs.get(i + 1).copied(), cx) {
            let ty =
                ty.map_err(|(why, hint)| skip(&name, line, format!("parameter `{pname}`: {why}"), hint))?;
            length_of_previous = true;
            params.push(Param::new(pname, ty, pretty(&pt.ty)));
            continue;
        }
        if let Some(found) = bare_callback(&pt.ty, cx) {
            let (ty, nullable) = found
                .map_err(|(why, hint)| skip(&name, line, format!("parameter `{pname}`: {why}"), hint))?;
            let mut param = Param::new(pname, ty, pretty(&pt.ty));
            param.callback = antweft_core::CallbackStyle::Bare { nullable };
            params.push(param);
            continue;
        }
        let generics = fn_generics(sig).unwrap_or_default();
        let ty = callback_type(&pt.ty, &generics, cx)
            .unwrap_or_else(|| param_type(&pt.ty, cx))
            .map_err(|(why, hint)| skip(&name, line, format!("parameter `{pname}`: {why}"), hint))?;
        params.push(Param::new(pname, ty, pretty(&pt.ty)));
    }

    let (result, native_result) = match &sig.output {
        ReturnType::Default => (None, None),
        // `impl Iterator<Item = T>`: collected into a list as the call returns.
        ReturnType::Type(_, ty) if iterator_item(ty).is_some() => {
            let item = iterator_item(ty).expect("checked");
            let r = return_type(&item, cx)
                .map_err(|(why, hint)| skip(&name, line, format!("returns an iterator of {why}"), hint))?;
            let item = r.ok_or_else(|| skip(&name, line, "returns an iterator of `()`", None))?;
            (
                Some(Type::List {
                    item: Box::new(item),
                    borrowed: false,
                }),
                Some(pretty(ty)),
            )
        }
        ReturnType::Type(_, ty) => {
            let r = return_type(ty, cx)
                .map_err(|(why, hint)| skip(&name, line, format!("returns {why}"), hint))?;
            (r, Some(pretty(ty)))
        }
    };
    for p in &params {
        if let Some(why) = param_object_problem(&p.ty, &p.native) {
            return Err(skip(
                &name,
                line,
                format!("parameter `{}`: {why}", p.name),
                Some("take `&T` or `&mut T`"),
            ));
        }
    }
    if let Some(r) = &result
        && let Some(why) = result_object_problem(r)
    {
        return Err(skip(&name, line, format!("returns {why}"), None));
    }
    let mut f = Function::new(name, params, result, native_result, line);
    // An `async fn` (or method) runs to completion on a worker thread while Python awaits it.
    if sig.asyncness.is_some() {
        f.is_async = true;
        f.gil = antweft_core::Gil::Release;
    }
    // `///` lines arrive as `#[doc = "..."]` attributes.
    let lines: Vec<String> = attrs
        .iter()
        .filter(|a| a.path().is_ident("doc"))
        .filter_map(|a| match &a.meta {
            syn::Meta::NameValue(nv) => match &nv.value {
                syn::Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Str(s),
                    ..
                }) => Some(s.value()),
                _ => None,
            },
            _ => None,
        })
        .collect();
    f.doc = antweft_core::doc_text(lines.iter().map(String::as_str));
    Ok(f)
}

fn contains_object(t: &Type) -> bool {
    match t {
        Type::Object { .. } => true,
        Type::List { item: x, .. } | Type::Option { some: x } | Type::Set { item: x } => contains_object(x),
        Type::Map { key, value } => contains_object(key) || contains_object(value),
        Type::Result { ok, err } => ok.as_deref().is_some_and(contains_object) || contains_object(err),
        Type::Record(r) => r.fields.iter().any(|f| contains_object(&f.ty)),
        _ => false,
    }
}

/// Objects are passed by reference, on their own.
fn param_object_problem(t: &Type, native: &str) -> Option<String> {
    match t {
        Type::Object { name, .. } if !native.trim_start().starts_with('&') => Some(format!(
            "`{native}`, a class taken by value, which would move it out of Python"
        )),
        Type::Object { .. } => None,
        t if contains_object(t) => Some(format!(
            "`{native}`: objects inside lists or options can't be passed yet"
        )),
        _ => None,
    }
}

/// Objects come back on their own, optionally, or as a `Result`'s value.
fn result_object_problem(t: &Type) -> Option<String> {
    match t {
        Type::Object { .. } => None,
        Type::Option { some } if matches!(**some, Type::Object { .. }) => None,
        Type::Result { ok: Some(ok), .. } => result_object_problem(ok),
        t if contains_object(t) => Some(format!(
            "`{}`: objects inside lists or records can't be returned yet",
            t.python()
        )),
        _ => None,
    }
}

/// The generic parameters that are callbacks (`F: Fn(i64) -> i64`, in the list or a `where`
/// clause), by name; `None` if there are any other generics, which can't cross.
fn fn_generics(sig: &Signature) -> Option<HashMap<String, Vec<syn::TypeParamBound>>> {
    let mut out: HashMap<String, Vec<syn::TypeParamBound>> = HashMap::new();
    for p in &sig.generics.params {
        match p {
            syn::GenericParam::Type(t) => {
                out.entry(t.ident.to_string())
                    .or_default()
                    .extend(t.bounds.iter().cloned());
            }
            _ => return None, // lifetimes and consts
        }
    }
    if let Some(w) = &sig.generics.where_clause {
        for pred in &w.predicates {
            match pred {
                syn::WherePredicate::Type(t) => {
                    let syn::Type::Path(p) = &t.bounded_ty else {
                        return None;
                    };
                    let name = p.path.get_ident()?.to_string();
                    out.get_mut(&name)?.extend(t.bounds.iter().cloned());
                }
                _ => return None,
            }
        }
    }
    out.values().all(|b| fn_bound(b).is_some()).then_some(out)
}

/// The `Fn(..) -> R` among bounds (with only `Send`, `Sync` or `Copy`/`Clone` beside it).
fn fn_bound(bounds: &[syn::TypeParamBound]) -> Option<&syn::ParenthesizedGenericArguments> {
    let mut found = None;
    for b in bounds {
        match b {
            syn::TypeParamBound::Trait(t) => {
                let seg = t.path.segments.last()?;
                match (seg.ident.to_string().as_str(), &seg.arguments) {
                    ("Fn" | "FnMut" | "FnOnce", PathArguments::Parenthesized(p)) => found = Some(p),
                    ("Send" | "Sync" | "Copy" | "Clone", _) => {}
                    _ => return None,
                }
            }
            // `+ 'static` would keep the callback past the call: not in M4.
            syn::TypeParamBound::Lifetime(_) => return None,
            _ => return None,
        }
    }
    found
}

/// A callback's type, from its `Fn(..) -> R`.
fn callback(p: &syn::ParenthesizedGenericArguments, cx: &Types) -> Result<Type, Why> {
    let mut params = Vec::new();
    for (i, input) in p.inputs.iter().enumerate() {
        let t = param_type(input, cx)
            .map_err(|(why, hint)| (format!("its argument {} is {why}", i + 1), hint))?;
        if contains_object(&t) || matches!(t, Type::Callback { .. }) {
            return Err((
                format!(
                    "its argument {} is `{}`, which a callback can't receive yet",
                    i + 1,
                    pretty(input)
                ),
                None,
            ));
        }
        // A view: Python gets a NumPy copy, so it can't write into the caller's array.
        if matches!(t, Type::Array { mutable: true, .. }) {
            return Err((
                format!(
                    "its argument {} is `{}`, an array to write into; a callback gets a copy",
                    i + 1,
                    pretty(input)
                ),
                Some("take an `ArrayView` and return what the callback computes"),
            ));
        }
        if matches!(t, Type::Array { .. }) && !pretty(input).contains("ArrayView") {
            return Err((
                format!(
                    "its argument {} is `{}`; a callback receives arrays as views",
                    i + 1,
                    pretty(input)
                ),
                Some("take an `ArrayView1<f32>` (or `ArrayView2`, `ArrayViewD`, ...)"),
            ));
        }
        params.push((t, pretty(input)));
    }
    let result = match &p.output {
        ReturnType::Default => None,
        ReturnType::Type(_, t) => match return_type(t, cx) {
            Ok(Some(Type::Array { .. })) => {
                return Err((
                    "a callback returning an array; return a `Vec` (a list in Python)".into(),
                    None,
                ));
            }
            Ok(Some(Type::Result { .. })) => {
                return Err((
                    "a callback returning `Result`; raise an exception in Python instead".into(),
                    None,
                ));
            }
            Ok(r) => r.map(Box::new),
            Err((why, hint)) => return Err((format!("it returns {why}"), hint)),
        },
    };
    if result.as_deref().is_some_and(contains_object) {
        return Err(("a callback returning an object".into(), None));
    }
    Ok(Type::Callback { params, result })
}

/// `impl Fn(..)`, `&dyn Fn(..)` or a generic `F`: the callback's `Fn` arguments, if `ty` is one.
fn callback_type(
    ty: &syn::Type,
    generics: &HashMap<String, Vec<syn::TypeParamBound>>,
    cx: &Types,
) -> Option<Result<Type, Why>> {
    let bounds: Vec<syn::TypeParamBound> = match ty {
        syn::Type::ImplTrait(t) => t.bounds.iter().cloned().collect(),
        syn::Type::Reference(r) if r.mutability.is_none() => match &*r.elem {
            syn::Type::TraitObject(t) => t.bounds.iter().cloned().collect(),
            _ => return None,
        },
        syn::Type::Path(p) => match p.path.get_ident().and_then(|i| generics.get(&i.to_string())) {
            Some(b) => b.clone(),
            // `Box<dyn Fn(..)>`, `Arc<dyn Fn(..)>`: owned, so native code could keep it past the call.
            None => {
                let seg = p.path.segments.last()?;
                let PathArguments::AngleBracketed(args) = &seg.arguments else {
                    return None;
                };
                let Some(syn::GenericArgument::Type(syn::Type::TraitObject(t))) = args.args.first() else {
                    return None;
                };
                if !matches!(seg.ident.to_string().as_str(), "Box" | "Arc" | "Rc")
                    || fn_bound_any(&t.bounds).is_none()
                {
                    return None;
                }
                return Some(Err((
                    format!(
                        "`{}`, a callback native code could keep after the call returns",
                        pretty(ty)
                    ),
                    Some(
                        "take `impl Fn(..) -> R` (or `&dyn Fn`), used only during the call; callbacks kept for later aren't supported yet",
                    ),
                )));
            }
        },
        _ => return None,
    };
    Some(match fn_bound(&bounds) {
        Some(p) => {
            callback(p, cx).map_err(|(why, hint)| (format!("`{}`, a callback: {why}", pretty(ty)), hint))
        }
        None => Err((
            format!(
                "`{}`, a callback Antweft can't call (it must be `Fn`, used only during the call)",
                pretty(ty)
            ),
            Some("take `impl Fn(..) -> R` without `'static`; callbacks kept for later aren't supported yet"),
        )),
    })
}

/// Whether bounds name an `Fn` trait at all (whatever else is beside it).
fn fn_bound_any(bounds: &syn::punctuated::Punctuated<syn::TypeParamBound, syn::Token![+]>) -> Option<()> {
    bounds
        .iter()
        .any(|b| matches!(b, syn::TypeParamBound::Trait(t) if t.path.segments.last().is_some_and(|s| matches!(s.ident.to_string().as_str(), "Fn" | "FnMut" | "FnOnce"))))
        .then_some(())
}

/// Function-level reasons to skip, before looking at types.
fn signature_problem(attrs: &[syn::Attribute], sig: &Signature) -> Option<(String, Option<&'static str>)> {
    if fn_generics(sig).is_none() {
        return Some((
            "is generic; generic functions can't cross a C boundary".into(),
            Some(
                "export a wrapper with concrete types, e.g. `pub fn largest_i64(a: i64, b: i64) -> i64 { largest(a, b) }`",
            ),
        ));
    }
    if sig.unsafety.is_some() {
        return Some((
            "is `unsafe`; Python can't uphold its safety conditions".into(),
            Some("export a safe wrapper that checks the conditions and calls it"),
        ));
    }
    if sig.variadic.is_some() {
        return Some(("takes variadic arguments (`...`)".into(), None));
    }
    if let Some(abi) = &sig.abi {
        let name = abi.name.as_ref().map(|n| n.value()).unwrap_or_default();
        if !(name.is_empty() || name == "C" || name == "Rust") {
            return Some((format!("uses the `extern \"{name}\"` calling convention"), None));
        }
    }
    if attrs.iter().any(|a| a.path().is_ident("cfg")) {
        return Some((
            "has `#[cfg(...)]`, so it may not exist in every build".into(),
            Some("export it without `#[cfg]`, or add `// antweft: skip` above it to silence this"),
        ));
    }
    None
}

/// The file's own top-level structs and enums, by name, for resolving records and enums.
struct Types<'a> {
    items: HashMap<String, TypeItem<'a>>,
    /// `type Hook = extern "C" fn(..);`: plain C function pointer types.
    fn_aliases: HashMap<String, &'a syn::TypeBareFn>,
    /// `pub extern "C" fn free_x(ptr: *mut X)`: a struct handed out as a raw pointer, and its
    /// destructor. `X` -> the destructor's name.
    raw_classes: HashMap<String, String>,
    /// Structs that become Python classes: a private field (or none) and an inherent
    /// `impl` with `pub fn`s.
    classes: std::collections::HashSet<String>,
    /// Inside `impl X`: what `Self` means.
    self_name: Option<String>,
}

#[derive(Clone, Copy)]
enum TypeItem<'a> {
    Struct(&'a syn::ItemStruct),
    Enum(&'a syn::ItemEnum),
}

impl<'a> Types<'a> {
    fn collect(items: &'a [Item]) -> Types<'a> {
        let mut map = HashMap::new();
        for item in items {
            match item {
                Item::Struct(s) => {
                    map.insert(s.ident.unraw().to_string(), TypeItem::Struct(s));
                }
                Item::Enum(e) => {
                    map.insert(e.ident.unraw().to_string(), TypeItem::Enum(e));
                }
                _ => {}
            }
        }
        let mut fn_aliases = HashMap::new();
        for item in items {
            if let Item::Type(t) = item
                && let syn::Type::BareFn(f) = &*t.ty
            {
                fn_aliases.insert(t.ident.unraw().to_string(), f);
            }
        }
        let mut raw_classes = HashMap::new();
        for item in items {
            if let Item::Fn(f) = item
                && let Some(t) = raw_destructor_of(f)
                && map.contains_key(&t)
            {
                raw_classes.insert(t, f.sig.ident.to_string());
            }
        }
        let mut classes = std::collections::HashSet::new();
        for item in items {
            if let Item::Impl(i) = item
                && i.trait_.is_none()
                && let Some(name) = impl_name(i)
                && let Some(TypeItem::Struct(st)) = map.get(&name)
                && is_class_struct(st)
                && i.items
                    .iter()
                    .any(|it| matches!(it, syn::ImplItem::Fn(f) if matches!(f.vis, Visibility::Public(_))))
            {
                classes.insert(name);
            }
        }
        Types {
            items: map,
            fn_aliases,
            raw_classes,
            classes,
            self_name: None,
        }
    }

    /// The same context inside `impl <name>`, where `Self` is `name`.
    fn in_impl(&self, name: &str) -> Types<'a> {
        Types {
            items: self.items.iter().map(|(k, v)| (k.clone(), *v)).collect(),
            fn_aliases: self.fn_aliases.clone(),
            raw_classes: self.raw_classes.clone(),
            classes: self.classes.clone(),
            self_name: Some(name.to_string()),
        }
    }

    /// The class `id` names (`Self` inside an impl), if it names one.
    fn class(&self, id: &str) -> Option<String> {
        let id = if id == "Self" {
            self.self_name.as_deref()?
        } else {
            id
        };
        self.classes.contains(id).then(|| id.to_string())
    }

    /// `name` as a record or enum, following nested records; `seen` catches a record that
    /// contains itself.
    fn resolve(&self, name: &str, seen: &mut Vec<String>) -> Result<Type, Why> {
        let Some(item) = self.items.get(name) else {
            return Err((
                format!("`{name}`, which isn't defined in this file"),
                Some("records and enums must be `pub struct`/`pub enum` items in the same file"),
            ));
        };
        match item {
            TypeItem::Struct(s) => self.record(name, s, seen),
            TypeItem::Enum(e) => enumeration(name, e),
        }
    }

    fn record(&self, name: &str, s: &syn::ItemStruct, seen: &mut Vec<String>) -> Result<Type, Why> {
        if !matches!(s.vis, Visibility::Public(_)) {
            return Err((
                format!("`{name}`, which isn't `pub`"),
                Some("make the struct `pub`"),
            ));
        }
        if !s.generics.params.is_empty() {
            return Err((
                format!("`{name}`, a generic struct; records need concrete field types"),
                None,
            ));
        }
        if seen.iter().any(|n| n == name) {
            return Err((
                format!("`{name}`, a record that contains itself"),
                Some("a record can't hold itself by value; use an id or an index instead"),
            ));
        }
        let syn::Fields::Named(named) = &s.fields else {
            return Err((
                format!("`{name}`, a tuple or unit struct; records need named fields"),
                Some("give the fields names, e.g. `pub struct Point { pub x: f64, pub y: f64 }`"),
            ));
        };
        seen.push(name.to_string());
        let mut fields = Vec::new();
        for f in &named.named {
            let fname = f
                .ident
                .as_ref()
                .expect("named fields have names")
                .unraw()
                .to_string();
            if !matches!(f.vis, Visibility::Public(_)) {
                seen.pop();
                return Err((
                    format!(
                        "`{name}`: field `{fname}` isn't `pub`, and records cross by copy, field by field"
                    ),
                    Some("make every field `pub`, or keep the struct private to Rust"),
                ));
            }
            // A fixed-size array of numbers: a list of exactly N items, or with two or more
            // dimensions a NumPy array of that shape.
            if let syn::Type::Array(_) = &f.ty {
                match self.fixed_array(&f.ty, seen) {
                    Ok((ty, len, shape)) => {
                        fields.push(Field {
                            name: fname,
                            ty,
                            native: pretty(&f.ty),
                            len,
                            shape,
                        });
                        continue;
                    }
                    Err((why, hint)) => {
                        seen.pop();
                        return Err((format!("`{name}`: field `{fname}`: {why}"), hint));
                    }
                }
            }
            let ty = match self.field_type(&f.ty, seen).and_then(|t| {
                if contains_object(&t) {
                    Err((
                        format!(
                            "`{}`, a class; records cross by copy, so they can't hold objects",
                            pretty(&f.ty)
                        ),
                        None,
                    ))
                } else {
                    Ok(t)
                }
            }) {
                Ok(t) => t,
                Err((why, hint)) => {
                    seen.pop();
                    return Err((format!("`{name}`: field `{fname}`: {why}"), hint));
                }
            };
            fields.push(Field {
                name: fname,
                ty,
                native: pretty(&f.ty),
                len: None,
                shape: Vec::new(),
            });
        }
        seen.pop();
        Ok(Type::Record(Record {
            name: name.to_string(),
            fields,
            line: s.ident.span().start().line,
            union: false,
        }))
    }

    /// A record's fixed-size array field (`[f32; 3]`, `[[f32; 4]; 4]`) of numbers or `bool`: its
    /// type, and its length (one dimension: a list) or shape (more: an array).
    fn fixed_array(
        &self,
        ty: &syn::Type,
        seen: &mut Vec<String>,
    ) -> Result<(Type, Option<usize>, Vec<usize>), Why> {
        let mut dims = Vec::new();
        let mut cur = ty;
        while let syn::Type::Array(a) = cur {
            let n = match &a.len {
                syn::Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Int(i),
                    ..
                }) => i.base10_parse::<usize>().ok().filter(|n| *n > 0),
                _ => None,
            };
            let Some(n) = n else {
                return Err((
                    format!(
                        "`{}`: its length `{}` isn't a number written out",
                        pretty(ty),
                        a.len.to_token_stream()
                    ),
                    Some("write the length as a number, e.g. `[f32; 4]`"),
                ));
            };
            dims.push(n);
            cur = &a.elem;
        }
        let item = self.field_type(cur, seen)?;
        if !matches!(item, Type::Int { .. } | Type::Float { .. } | Type::Bool) {
            return Err((
                format!(
                    "`{}`, a fixed-size array of `{}`; only arrays of numbers or `bool` cross",
                    pretty(ty),
                    pretty(cur)
                ),
                Some("use `Vec<T>`"),
            ));
        }
        if dims.len() > antweft_core::MAX_DIMS {
            return Err((
                format!(
                    "`{}`: at most {} dimensions cross",
                    pretty(ty),
                    antweft_core::MAX_DIMS
                ),
                None,
            ));
        }
        Ok(if dims.len() == 1 {
            (
                Type::List {
                    item: Box::new(item),
                    borrowed: false,
                },
                Some(dims[0]),
                Vec::new(),
            )
        } else {
            (
                Type::Array {
                    item: Box::new(item),
                    ndim: Some(dims.len() as u8),
                    mutable: false,
                },
                None,
                dims,
            )
        })
    }

    /// A record field: owned types only (a record crosses by copy and outlives the call).
    fn field_type(&self, ty: &syn::Type, seen: &mut Vec<String>) -> Result<Type, Why> {
        match ty {
            syn::Type::Reference(_) => Err((
                format!("`{}`, a reference, which a list or record can't hold", pretty(ty)),
                Some("use `String` for `&str` and `Vec<T>` for `&[T]`"),
            )),
            _ => match self.path_type(ty, seen) {
                Some(r) => r,
                None => Err(other(ty)),
            },
        }
    }

    /// Scalars, owned strings and bytes, lists, options, records and enums; shared by
    /// parameters, return values and record fields.
    fn path_type(&self, ty: &syn::Type, seen: &mut Vec<String>) -> Option<Result<Type, Why>> {
        let syn::Type::Path(tp) = ty else { return None };
        if tp.qself.is_some() {
            return None;
        }
        let seg = tp.path.segments.last()?;
        let id = seg.ident.to_string();
        Some(match id.as_str() {
            "Vec" => match single_arg(&seg.arguments) {
                Some(syn::Type::Path(inner)) if inner.path.is_ident("u8") => Ok(Type::Bytes),
                Some(inner) => self
                    .field_type(inner, seen)
                    .map(|item| Type::List {
                        item: Box::new(item),
                        borrowed: false,
                    })
                    .map_err(|(why, hint)| (format!("`{}`: its items are {why}", pretty(ty)), hint)),
                None => Err((format!("`{}`", pretty(ty)), None)),
            },
            // Maps and sets: keys must be hashable in Python and keys in Rust.
            "HashMap" | "BTreeMap" => match type_args(&seg.arguments).as_slice() {
                [k, v] => self
                    .field_type(k, seen)
                    .and_then(|t| map_key(t, k))
                    .and_then(|key| {
                        let value = self.field_type(v, seen).map_err(|(why, hint)| {
                            (format!("`{}`: its values are {why}", pretty(ty)), hint)
                        })?;
                        Ok(Type::Map {
                            key: Box::new(key),
                            value: Box::new(value),
                        })
                    }),
                _ => Err((
                    format!("`{}`, a map with a custom hasher or missing types", pretty(ty)),
                    None,
                )),
            },
            "HashSet" | "BTreeSet" => match type_args(&seg.arguments).as_slice() {
                [t] => self
                    .field_type(t, seen)
                    .and_then(|x| map_key(x, t))
                    .map(|item| Type::Set { item: Box::new(item) }),
                _ => Err((
                    format!("`{}`, a set with a custom hasher or missing types", pretty(ty)),
                    None,
                )),
            },
            "Option" => match single_arg(&seg.arguments) {
                Some(inner) if is_named(inner, "Option") => Err((
                    format!(
                        "`{}`; an option inside an option can't be told apart in Python",
                        pretty(ty)
                    ),
                    None,
                )),
                Some(inner) => self
                    .field_type(inner, seen)
                    .map(|some| Type::Option { some: Box::new(some) })
                    .map_err(|(why, hint)| (format!("`{}`: its value is {why}", pretty(ty)), hint)),
                None => Err((format!("`{}`", pretty(ty)), None)),
            },
            _ if tp.path.segments.len() == 1 && self.class(&id).is_some() => Ok(Type::Object {
                name: self.class(&id).expect("checked"),
                mutable: false,
            }),
            _ if tp.path.segments.len() == 1 && self.items.contains_key(&id) => self.resolve(&id, seen),
            _ => return path_type(ty),
        })
    }
}

/// A fieldless `pub enum` with integer values (explicit or counted up from the last one).
fn enumeration(name: &str, e: &syn::ItemEnum) -> Result<Type, Why> {
    if !matches!(e.vis, Visibility::Public(_)) {
        return Err((
            format!("`{name}`, which isn't `pub`"),
            Some("make the enum `pub`"),
        ));
    }
    if !e.generics.params.is_empty() {
        return Err((format!("`{name}`, a generic enum"), None));
    }
    let mut variants = Vec::new();
    let mut next: i64 = 0;
    for v in &e.variants {
        if !matches!(v.fields, syn::Fields::Unit) {
            return Err((
                format!(
                    "`{name}`, an enum whose variant `{}` carries data; enums with data aren't supported yet",
                    v.ident
                ),
                Some("fieldless enums work (e.g. `pub enum Color { Red, Green }`); for data, use a record"),
            ));
        }
        if let Some((_, expr)) = &v.discriminant {
            next = int_value(expr).ok_or_else(|| {
                (
                    format!("`{name}`: the value of `{}` isn't a plain integer", v.ident),
                    Some("write the value as an integer literal, e.g. `Red = 1`"),
                )
            })?;
        }
        variants.push(Variant {
            name: v.ident.unraw().to_string(),
            value: next,
        });
        next = next.wrapping_add(1);
    }
    if variants.is_empty() {
        return Err((format!("`{name}`, an enum with no variants"), None));
    }
    Ok(Type::Enum(Enum {
        name: name.to_string(),
        variants,
        line: e.ident.span().start().line,
    }))
}

/// An integer literal, possibly negated, e.g. `3`, `-1`, `0x10`.
fn int_value(expr: &syn::Expr) -> Option<i64> {
    match expr {
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Int(i),
            ..
        }) => i.base10_parse::<i64>().ok(),
        syn::Expr::Unary(syn::ExprUnary {
            op: syn::UnOp::Neg(_),
            expr,
            ..
        }) => int_value(expr).map(|v| -v),
        syn::Expr::Paren(p) => int_value(&p.expr),
        syn::Expr::Group(g) => int_value(&g.expr),
        _ => None,
    }
}

fn is_named(ty: &syn::Type, name: &str) -> bool {
    matches!(ty, syn::Type::Path(p) if p.path.segments.last().is_some_and(|s| s.ident == name))
}

type Why = (String, Option<&'static str>);

fn int(signed: bool, bits: u8) -> Type {
    Type::Int { signed, bits }
}

/// Scalars plus owned strings and bytes; shared by parameters and return values.
fn path_type(ty: &syn::Type) -> Option<Result<Type, Why>> {
    let syn::Type::Path(tp) = ty else { return None };
    if tp.qself.is_some() {
        return None;
    }
    let seg = tp.path.segments.last()?;
    let id = seg.ident.to_string();
    let t = match id.as_str() {
        "bool" => Type::Bool,
        "i8" => int(true, 8),
        "i16" => int(true, 16),
        "i32" => int(true, 32),
        "i64" => int(true, 64),
        "u8" => int(false, 8),
        "u16" => int(false, 16),
        "u32" => int(false, 32),
        "u64" => int(false, 64),
        // Every platform Antweft supports is 64-bit.
        "isize" => int(true, 64),
        "usize" => int(false, 64),
        "f32" => Type::Float { bits: 32 },
        "f64" => Type::Float { bits: 64 },
        // C's names, from `std::os::raw` / `std::ffi`: the sizes they have on
        // every platform Antweft supports, and `c_long`'s on this one (32-bit on Windows).
        "c_char" | "c_schar" => int(true, 8),
        "c_uchar" => int(false, 8),
        "c_short" => int(true, 16),
        "c_ushort" => int(false, 16),
        "c_int" => int(true, 32),
        "c_uint" => int(false, 32),
        "c_long" => int(true, if cfg!(windows) { 32 } else { 64 }),
        "c_ulong" => int(false, if cfg!(windows) { 32 } else { 64 }),
        "c_longlong" => int(true, 64),
        "c_ulonglong" => int(false, 64),
        "c_float" => Type::Float { bits: 32 },
        "c_double" => Type::Float { bits: 64 },
        "String" => Type::String,
        "i128" | "u128" => {
            return Some(Err((
                format!("`{id}`; 128-bit integers can't cross the C ABI portably"),
                Some("use `i64`/`u64`, or pass the value as bytes"),
            )));
        }
        "char" => {
            return Some(Err((
                "`char`, which isn't in the type table yet".into(),
                Some("use `String` (one-character strings) or `u32`"),
            )));
        }
        "HashMap" | "BTreeMap" | "HashSet" | "BTreeSet" => {
            return Some(Err((
                format!("`{}`; maps and sets aren't supported yet", pretty(ty)),
                None,
            )));
        }
        "Box" | "Rc" | "Arc" | "RefCell" | "Cell" | "Mutex" => {
            return Some(Err((
                format!("`{}`; smart pointers arrive with objects in M3", pretty(ty)),
                None,
            )));
        }
        _ if seg.arguments.is_empty() && id.starts_with(|c: char| c.is_uppercase()) => {
            return Some(Err((
                format!("`{}`, which isn't defined in this file", pretty(ty)),
                Some("records and enums must be `pub struct`/`pub enum` items in the same file"),
            )));
        }
        _ => return None,
    };
    Some(Ok(t))
}

fn single_arg(args: &PathArguments) -> Option<&syn::Type> {
    let PathArguments::AngleBracketed(a) = args else {
        return None;
    };
    match a.args.first()? {
        GenericArgument::Type(t) if a.args.len() == 1 => Some(t),
        _ => None,
    }
}

/// An `ndarray` array type, by its last path segment: `ArrayView2<f32>`, `ArrayViewMutD<u8>`,
/// `Array<f64, Ix3>`, `Array1<i32>`. `(view, mutable, ndim, item)`; `ndim` `None` is dynamic.
/// An `ndarray` type's parts: `(view, mutable, ndim, item)`.
type NdParts = (bool, bool, Option<u8>, Type);

fn ndarray_type(ty: &syn::Type) -> Option<Result<NdParts, Why>> {
    let syn::Type::Path(p) = ty else { return None };
    let seg = p.path.segments.last()?;
    let name = seg.ident.to_string();
    let (view, mutable, rest) = if let Some(r) = name.strip_prefix("ArrayViewMut") {
        (true, true, r)
    } else if let Some(r) = name.strip_prefix("ArrayView") {
        (true, false, r)
    } else {
        (false, false, name.strip_prefix("Array")?)
    };
    let PathArguments::AngleBracketed(a) = &seg.arguments else {
        return None;
    };
    let types: Vec<&syn::Type> = a
        .args
        .iter()
        .filter_map(|g| match g {
            syn::GenericArgument::Type(t) => Some(t),
            _ => None,
        })
        .collect();
    let ndim_of = |s: &str| -> Option<Option<u8>> {
        match s {
            "D" | "IxDyn" => Some(None),
            s => s
                .trim_start_matches("Ix")
                .parse::<u8>()
                .ok()
                .filter(|n| (1..=6).contains(n))
                .map(Some),
        }
    };
    let (item, ndim) = match (rest, types.as_slice()) {
        ("", [item, dim]) => {
            let syn::Type::Path(d) = dim else { return None };
            let d = d.path.segments.last()?.ident.to_string();
            (*item, ndim_of(&d)?)
        }
        (r, [item]) if !r.is_empty() => (*item, ndim_of(r)?),
        _ => return None,
    };
    let item = match path_type(item) {
        Some(Ok(t @ (Type::Bool | Type::Int { .. } | Type::Float { .. }))) => t,
        _ => {
            return Some(Err((
                format!("`{}`: an array's items must be numbers or `bool`", pretty(ty)),
                None,
            )));
        }
    };
    if matches!(item, Type::Int { bits: 128, .. }) {
        return Some(Err((
            format!("`{}`: 128-bit integers don't cross", pretty(ty)),
            None,
        )));
    }
    Some(Ok((view, mutable, ndim, item)))
}

fn param_type(ty: &syn::Type, cx: &Types) -> Result<Type, Why> {
    match ty {
        syn::Type::Paren(p) => param_type(&p.elem, cx),
        syn::Type::Group(g) => param_type(&g.elem, cx),
        // `&Counter` / `&mut Counter`: an object, borrowed for the call.
        syn::Type::Reference(r) if matches!(&*r.elem, syn::Type::Path(p) if p.path.get_ident().is_some_and(|i| cx.class(&i.to_string()).is_some())) =>
        {
            let syn::Type::Path(p) = &*r.elem else {
                unreachable!()
            };
            let name = cx
                .class(&p.path.get_ident().expect("checked").to_string())
                .expect("checked");
            Ok(Type::Object {
                name,
                mutable: r.mutability.is_some(),
            })
        }
        // `&mut [f32]`: a NumPy array (or other writable buffer) the function writes into.
        syn::Type::Reference(r)
            if r.mutability.is_some()
                && matches!(&*r.elem, syn::Type::Slice(s) if matches!(path_type(&s.elem), Some(Ok(Type::Int { bits: 8 | 16 | 32 | 64, .. } | Type::Float { .. } | Type::Bool)))) =>
        {
            let syn::Type::Slice(sl) = &*r.elem else {
                unreachable!()
            };
            let Some(Ok(item)) = path_type(&sl.elem) else {
                unreachable!()
            };
            Ok(Type::Array {
                item: Box::new(item),
                ndim: Some(1),
                mutable: true,
            })
        }
        // `ndarray` views over the caller's memory: `ArrayView2<f32>`, `ArrayViewMut3<u8>`, ...
        t if ndarray_type(t).is_some() => match ndarray_type(t).expect("checked") {
            Ok((true, mutable, ndim, item)) => Ok(Type::Array {
                item: Box::new(item),
                ndim,
                mutable,
            }),
            Ok((false, ..)) => Err((
                format!("`{}`, an owned array", pretty(ty)),
                Some(
                    "take a view (`ArrayView2<f32>`, or `ArrayViewMut2<f32>` to write into it); views don't copy",
                ),
            )),
            Err(e) => Err(e),
        },
        syn::Type::Reference(r) => {
            if r.mutability.is_some() {
                return Err((
                    format!(
                        "`{}`; mutable references (in/out parameters) arrive later",
                        pretty(ty)
                    ),
                    Some("return the new value instead"),
                ));
            }
            match &*r.elem {
                syn::Type::Path(p) if p.path.is_ident("str") => Ok(Type::String),
                syn::Type::Slice(s) if matches!(&*s.elem, syn::Type::Path(p) if p.path.is_ident("u8")) => {
                    Ok(Type::Bytes)
                }
                syn::Type::Path(p) if p.path.is_ident("String") => Err((
                    "`&String`".into(),
                    Some("take `&str` instead; it accepts every string"),
                )),
                syn::Type::Slice(s) => match &*s.elem {
                    syn::Type::Path(p) if p.path.is_ident("str") => Err(other(ty)),
                    item => cx
                        .field_type(item, &mut Vec::new())
                        .map(|item| Type::List {
                            item: Box::new(item),
                            borrowed: true,
                        })
                        .map_err(|(why, hint)| (format!("`{}`: its items are {why}", pretty(ty)), hint)),
                },
                // `&HashMap<K, V>`, `&BTreeSet<T>`, ...: borrowed from a temporary.
                syn::Type::Path(p)
                    if p.path.segments.last().is_some_and(|s| {
                        matches!(
                            s.ident.to_string().as_str(),
                            "HashMap" | "BTreeMap" | "HashSet" | "BTreeSet"
                        )
                    }) =>
                {
                    cx.path_type(&r.elem, &mut Vec::new())
                        .unwrap_or_else(|| Err(other(ty)))
                }
                syn::Type::Path(p)
                    if p.path
                        .get_ident()
                        .is_some_and(|i| cx.items.contains_key(&i.to_string())) =>
                {
                    let name = p.path.get_ident().expect("checked").to_string();
                    cx.resolve(&name, &mut Vec::new())
                }
                _ => Err((
                    format!("`{}`, a reference Antweft can't carry yet", pretty(ty)),
                    None,
                )),
            }
        }
        syn::Type::Tuple(t) if t.elems.is_empty() => Err(("`()`".into(), None)),
        // `Option<&str>`, `Option<&[T]>`: a parameter may borrow inside an option.
        syn::Type::Path(tp) if is_named(ty, "Option") => {
            match tp.path.segments.last().and_then(|seg| single_arg(&seg.arguments)) {
                Some(inner @ syn::Type::Reference(_)) => param_type(inner, cx)
                    .map(|some| Type::Option { some: Box::new(some) })
                    .map_err(|(why, hint)| (format!("`{}`: its value is {why}", pretty(ty)), hint)),
                _ => cx
                    .path_type(ty, &mut Vec::new())
                    .unwrap_or_else(|| Err(other(ty))),
            }
        }
        _ => cx
            .path_type(ty, &mut Vec::new())
            .unwrap_or_else(|| Err(other(ty))),
    }
}

/// The type arguments of `HashMap<K, V>` and the like.
fn type_args(args: &PathArguments) -> Vec<&syn::Type> {
    match args {
        PathArguments::AngleBracketed(a) => a
            .args
            .iter()
            .filter_map(|g| match g {
                GenericArgument::Type(t) => Some(t),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// A map key or set item: numbers (not floats, which Rust can't hash), `bool`, `String`,
/// `Vec<u8>` and enums; `u8` alone would read as bytes, so it waits.
fn map_key(t: Type, ty: &syn::Type) -> Result<Type, Why> {
    match t {
        Type::Int {
            signed: false,
            bits: 8,
        } => Err((
            format!("`{}`, a `u8` key; byte keys arrive later", pretty(ty)),
            Some("use `u16` or wider for numeric keys"),
        )),
        Type::Int { .. } | Type::Bool | Type::String | Type::Bytes | Type::Enum(_) => Ok(t),
        other => Err((
            format!(
                "`{}` as a key: keys must be numbers, `bool`, `String`, bytes or enums, not {}",
                pretty(ty),
                other.python()
            ),
            None,
        )),
    }
}

/// `Ok(None)` means "returns nothing".
fn return_type(ty: &syn::Type, cx: &Types) -> Result<Option<Type>, Why> {
    match ty {
        // An owned `ndarray` array: its memory becomes the NumPy array's.
        t if ndarray_type(t).is_some() => match ndarray_type(t).expect("checked") {
            Ok((false, _, ndim, item)) => Ok(Some(Type::Array {
                item: Box::new(item),
                ndim,
                mutable: false,
            })),
            Ok((true, ..)) => Err((
                format!("`{}`, a view that can't outlive the call", pretty(ty)),
                Some("return an owned array (`Array2<f32>`, e.g. `view.to_owned()`)"),
            )),
            Err(e) => Err(e),
        },
        syn::Type::Paren(p) => return_type(&p.elem, cx),
        syn::Type::Group(g) => return_type(&g.elem, cx),
        syn::Type::Tuple(t) if t.elems.is_empty() => Ok(None),
        syn::Type::Never(_) => Err(("`!` (never returns)".into(), None)),
        // `*mut Report` of a type with a destructor: an object Python holds; NULL is None
        //.
        syn::Type::Ptr(p)
            if matches!(&*p.elem, syn::Type::Path(t)
                if t.path.get_ident().is_some_and(|i| cx.raw_classes.contains_key(&i.to_string()))) =>
        {
            let syn::Type::Path(t) = &*p.elem else {
                unreachable!()
            };
            Ok(Some(Type::Option {
                some: Box::new(Type::Object {
                    name: t.path.get_ident().expect("checked").to_string(),
                    mutable: false,
                }),
            }))
        }
        syn::Type::Reference(r) => {
            let is_static = r.lifetime.as_ref().is_some_and(|l| l.ident == "static");
            if !is_static || r.mutability.is_some() {
                return Err((
                    format!("`{}`, a borrowed value that can't outlive the call", pretty(ty)),
                    Some("return an owned `String` or `Vec<u8>` instead"),
                ));
            }
            match &*r.elem {
                syn::Type::Path(p) if p.path.is_ident("str") => Ok(Some(Type::String)),
                syn::Type::Slice(s) if matches!(&*s.elem, syn::Type::Path(p) if p.path.is_ident("u8")) => {
                    Ok(Some(Type::Bytes))
                }
                _ => Err((format!("`{}`", pretty(ty)), None)),
            }
        }
        syn::Type::Path(tp) if tp.path.segments.last().is_some_and(|s| s.ident == "Result") => {
            let seg = tp.path.segments.last().unwrap();
            let PathArguments::AngleBracketed(a) = &seg.arguments else {
                return Err((
                    "a `Result` alias without its types".into(),
                    Some("write `Result<T, E>` in full so Antweft can see both types"),
                ));
            };
            let types: Vec<&syn::Type> = a
                .args
                .iter()
                .filter_map(|g| match g {
                    GenericArgument::Type(t) => Some(t),
                    _ => None,
                })
                .collect();
            let [ok, _err] = types[..] else {
                return Err((
                    format!("`{}`; write `Result<T, E>` with both types", pretty(ty)),
                    None,
                ));
            };
            let ok = match return_type(ok, cx) {
                Ok(t) => t,
                Err((why, hint)) => return Err((format!("`Result` whose value is {why}"), hint)),
            };
            if matches!(ok, Some(Type::Result { .. })) {
                return Err(("a `Result` inside a `Result`".into(), None));
            }
            // The error becomes antweft.NativeError carrying the error's `Display` text.
            Ok(Some(Type::Result {
                ok: ok.map(Box::new),
                err: Box::new(Type::String),
            }))
        }
        _ => match cx.path_type(ty, &mut Vec::new()) {
            Some(r) => r.map(Some),
            None => Err(other(ty)),
        },
    }
}

/// A plain C function pointer: `extern "C" fn(..)`, an alias of one, or `Option` of either (then
/// Python may pass `None`). It carries no context, so Antweft gives it one of a pool of
/// trampolines. Returns the callback type and whether `None` is allowed.
fn bare_callback(ty: &syn::Type, cx: &Types) -> Option<Result<(Type, bool), Why>> {
    let (inner, nullable) = match ty {
        syn::Type::Path(p) if p.path.segments.last().is_some_and(|s| s.ident == "Option") => {
            let PathArguments::AngleBracketed(a) = &p.path.segments.last()?.arguments else {
                return None;
            };
            let Some(syn::GenericArgument::Type(t)) = a.args.first() else {
                return None;
            };
            (t, true)
        }
        t => (t, false),
    };
    let f: &syn::TypeBareFn = match inner {
        syn::Type::BareFn(f) => f,
        syn::Type::Path(p) => cx.fn_aliases.get(&p.path.get_ident()?.to_string())?,
        _ => return None,
    };
    let c_abi = f
        .abi
        .as_ref()
        .is_some_and(|a| a.name.as_ref().is_none_or(|n| n.value() == "C"));
    if !c_abi {
        return Some(Err((
            format!("`{}`, a Rust function pointer", pretty(ty)),
            Some("take `extern \"C\" fn(..)` for a plain C callback, or `impl Fn(..)`"),
        )));
    }
    let mut params = Vec::new();
    for a in &f.inputs {
        let t = match &a.ty {
            // `*const c_char`: text, as in C.
            syn::Type::Ptr(p)
                if p.const_token.is_some()
                    && matches!(&*p.elem, syn::Type::Path(e) if e.path.segments.last().is_some_and(|s| s.ident == "c_char")) =>
            {
                Type::String
            }
            t => match param_type(t, cx) {
                Ok(t @ (Type::Int { .. } | Type::Float { .. } | Type::Bool)) => t,
                _ => {
                    return Some(Err((
                        format!(
                            "`{}`: a C callback takes numbers, `bool` and `*const c_char` here",
                            pretty(ty)
                        ),
                        None,
                    )));
                }
            },
        };
        params.push((t, pretty(&a.ty)));
    }
    let result = match &f.output {
        ReturnType::Default => None,
        ReturnType::Type(_, t) => match param_type(t, cx) {
            Ok(t @ (Type::Int { .. } | Type::Float { .. } | Type::Bool)) => Some(Box::new(t)),
            _ => {
                return Some(Err((
                    format!("`{}`: a C callback returns a number or `bool` here", pretty(ty)),
                    None,
                )));
            }
        },
    };
    Some(Ok((Type::Callback { params, result }, nullable)))
}

/// `data: *const T, len: usize` side by side: one Python parameter, `bytes` for `u8` (and
/// `c_uchar`) or a list for other numbers, the way C's pointer and length are carried. `None` when this isn't such a pair.
fn raw_pair(ty: &syn::Type, next: Option<&FnArg>, cx: &Types) -> Option<Result<Type, Why>> {
    let syn::Type::Ptr(p) = ty else { return None };
    p.const_token?;
    let Some(FnArg::Typed(next)) = next else {
        return None;
    };
    let syn::Type::Path(len) = &*next.ty else {
        return None;
    };
    if !len
        .path
        .segments
        .last()
        .is_some_and(|s| s.ident == "usize" || s.ident == "size_t")
    {
        return None;
    }
    Some(match param_type(&p.elem, cx) {
        Ok(Type::Int {
            signed: false,
            bits: 8,
        }) => Ok(Type::Bytes),
        Ok(t @ (Type::Int { .. } | Type::Float { .. })) => Ok(Type::List {
            item: Box::new(t),
            borrowed: true,
        }),
        Ok(_) | Err(_) => Err((
            format!(
                "`{}` with a length: only numbers are carried this way",
                pretty(ty)
            ),
            Some("take `&[T]`, or a pointer to numbers and its `usize` length"),
        )),
    })
}

fn other(ty: &syn::Type) -> Why {
    let (what, hint) = match ty {
        syn::Type::Ptr(_) => (
            "raw pointers aren't carried",
            Some("take a safe type such as `&[u8]`"),
        ),
        syn::Type::BareFn(_) => (
            "a function pointer, which crosses only as a parameter",
            Some("take `impl Fn(..)`, or `extern \"C\" fn(..)` for a plain C callback"),
        ),
        syn::Type::ImplTrait(_) | syn::Type::TraitObject(_) => {
            ("traits can't cross a C boundary", Some("use a concrete type"))
        }
        syn::Type::Array(_) => ("fixed-size arrays aren't carried", Some("use `Vec<T>` or `&[T]`")),
        syn::Type::Tuple(_) => (
            "tuples aren't carried",
            Some("use a record: a `pub struct` with named `pub` fields"),
        ),
        _ => ("a type Antweft can't carry yet", None),
    };
    (format!("`{}`; {what}", pretty(ty)), hint)
}

fn nested_module(m: &syn::ItemMod, skipped: &mut Vec<Skipped>) {
    let Some((_, items)) = &m.content else { return };
    for item in items {
        match item {
            Item::Fn(f) if matches!(f.vis, Visibility::Public(_)) => skipped.push(skip(
                &format!("{}::{}", m.ident, f.sig.ident),
                f.sig.ident.span().start().line,
                format!(
                    "is inside `mod {}`; only top-level functions are exported",
                    m.ident
                ),
                Some("add a top-level `pub fn` that calls it"),
            )),
            Item::Mod(inner) => nested_module(inner, skipped),
            _ => {}
        }
    }
}

/// The type an inherent `impl` is for, if it's a plain name.
fn impl_name(i: &syn::ItemImpl) -> Option<String> {
    match &*i.self_ty {
        syn::Type::Path(p) if p.qself.is_none() => p.path.get_ident().map(|id| id.unraw().to_string()),
        _ => None,
    }
}

/// A struct with a private field, or none, is an object, not a record.
fn is_class_struct(s: &syn::ItemStruct) -> bool {
    matches!(s.vis, Visibility::Public(_))
        && s.generics.params.is_empty()
        && match &s.fields {
            syn::Fields::Named(n) => {
                n.named.is_empty() || n.named.iter().any(|f| !matches!(f.vis, Visibility::Public(_)))
            }
            syn::Fields::Unit => true,
            syn::Fields::Unnamed(_) => false,
        }
}

/// An `impl` block: a class's constructor, methods and static functions, or, for
/// anything else, the reason its methods are skipped.
fn impl_block(i: &syn::ItemImpl, cx: &Types, lines: &[&str], out: &mut Module, pub_traits: &[String]) {
    let owner = pretty(&i.self_ty);
    // A `pub trait` of this file implemented for a class: its methods are the class's too.
    // Other traits (Display, Drop, Clone, ...) aren't exported.
    let own_trait = i.trait_.as_ref().is_some_and(|(neg, path, _)| {
        neg.is_none() && path.segments.len() == 1 && pub_traits.contains(&path.segments[0].ident.to_string())
    });
    if i.trait_.is_some() && !own_trait {
        return;
    }
    let pub_fns: Vec<&syn::ImplItemFn> = i
        .items
        .iter()
        .filter_map(|it| match it {
            syn::ImplItem::Fn(f) if own_trait || matches!(f.vis, Visibility::Public(_)) => Some(f),
            _ => None,
        })
        .filter(|f| !marked_item(&f.attrs, &f.vis, lines, "skip"))
        .collect();
    if pub_fns.is_empty() {
        return;
    }
    let skip_all = |out: &mut Module, why: &str, hint: Option<&str>| {
        for f in &pub_fns {
            out.skipped.push(skip(
                &format!("{owner}.{}", f.sig.ident.unraw()),
                f.sig.ident.span().start().line,
                why.to_string(),
                hint,
            ));
        }
    };
    let Some(name) = impl_name(i) else {
        return skip_all(out, "is a method of a type Antweft can't name", None);
    };
    if !i.generics.params.is_empty() {
        return skip_all(
            out,
            "is in a generic `impl`; only concrete types become classes",
            None,
        );
    }
    if cx.class(&name).is_none() {
        let why = match cx.items.get(&name) {
            Some(TypeItem::Struct(st)) if matches!(st.vis, Visibility::Public(_)) && !is_class_struct(st) => {
                "is a method of a record (every field is `pub`); records cross by copy, so a method would change a copy"
            }
            _ => "is a method of a type that isn't a `pub struct` in this file",
        };
        return skip_all(
            out,
            why,
            Some("make a field private to turn the struct into a class"),
        );
    }
    let cx = cx.in_impl(&name);
    let line = match cx.items.get(&name) {
        Some(TypeItem::Struct(st)) => st.ident.span().start().line,
        _ => 0,
    };
    if !out.classes.iter().any(|c| c.name == name) {
        out.classes.push(Class {
            name: name.clone(),
            line,
            constructor: None,
            methods: Vec::new(),
            statics: Vec::new(),
            drop: None,
            file: None,
        });
    }
    for f in pub_fns {
        let shown = format!("{name}.{}", f.sig.ident.unraw());
        let at = f.sig.ident.span().start().line;
        let receiver = match f.sig.inputs.first() {
            Some(FnArg::Receiver(r)) => match (&r.reference, &r.mutability, r.colon_token) {
                (_, _, Some(_)) => {
                    out.skipped
                        .push(skip(&shown, at, "takes `self` with an explicit type", None));
                    continue;
                }
                (Some(_), Some(_), _) => Some(Receiver::Mut),
                (Some(_), None, _) => Some(Receiver::Shared),
                (None, _, _) => {
                    out.skipped.push(skip(
                        &shown,
                        at,
                        "takes `self` by value, which would move the object out of Python",
                        Some("take `&self` or `&mut self`"),
                    ));
                    continue;
                }
            },
            _ => None,
        };
        let mut func = match signature(&f.sig, &f.attrs, &cx, receiver.is_some()) {
            Ok(func) => func,
            Err(mut sk) => {
                sk.name = shown;
                out.skipped.push(sk);
                continue;
            }
        };
        func.apply_gil_marks(
            marked_item(&f.attrs, &f.vis, lines, "keep-gil"),
            marked_item(&f.attrs, &f.vis, lines, "release-gil"),
        );
        let class = out
            .classes
            .iter_mut()
            .find(|c| c.name == name)
            .expect("pushed above");
        let returns_self = |t: &Option<Type>| match t {
            Some(Type::Object { name: n, .. }) => *n == name,
            Some(Type::Result { ok: Some(ok), .. }) => {
                matches!(&**ok, Type::Object { name: n, .. } if *n == name)
            }
            _ => false,
        };
        match receiver {
            Some(receiver) => class.methods.push(Method {
                receiver,
                function: func,
            }),
            // An `async fn new` is an awaitable static function: Python's constructor can't await.
            None if func.name == "new" && returns_self(&func.result) && !func.is_async => {
                class.constructor = Some(func)
            }
            None => class.statics.push(func),
        }
    }
}

/// Rust type text with the spacing a person would write: `Vec<String>`, `&[u8]`, `&'static str`.
fn pretty(t: &impl ToTokens) -> String {
    let s = t.to_token_stream().to_string();
    let mut out = s
        .replace(" < ", "<")
        .replace("< ", "<")
        .replace(" >", ">")
        .replace(" ,", ",")
        .replace(" ;", ";")
        .replace("& ", "&")
        .replace("[ ", "[")
        .replace(" ]", "]")
        .replace(" :: ", "::")
        .replace("( ", "(")
        .replace(" )", ")")
        .replace("' ", "'")
        .replace("* const", "*const")
        .replace("* mut", "*mut")
        .replace("fn (", "fn(");
    while out.contains("  ") {
        out = out.replace("  ", " ");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c_abi_imports_and_exports() {
        let src = "extern \"C\" { fn core_a(x: u32) -> u32; static N: i32; }\n\
                   unsafe extern \"C\" { fn core_b(); }\n\
                   extern \"system\" { fn not_c(); }\n\
                   #[no_mangle] pub extern \"C\" fn one() {}\n\
                   #[unsafe(no_mangle)] pub extern \"C\" fn two() {}\n\
                   pub extern \"C\" fn mangled() {}\n\
                   #[no_mangle] extern \"C\" fn private() {}\n";
        let abi = c_abi(src);
        assert_eq!(abi.imports, vec!["core_a", "core_b"]);
        assert_eq!(abi.exports, vec!["one", "two"]);
    }
    use antweft_core::{Gil, Receiver};

    fn scan_src(src: &str) -> Module {
        scan("fast", Path::new("fast.rs"), src).expect("parses")
    }

    fn sigs(m: &Module) -> Vec<String> {
        m.functions.iter().map(|f| f.python_signature()).collect()
    }

    fn skips(m: &Module) -> Vec<(String, usize, String)> {
        m.skipped
            .iter()
            .map(|s| (s.name.clone(), s.line, s.reason.clone()))
            .collect()
    }

    #[test]
    fn ndarray_views_results_and_mut_slices_are_arrays() {
        let m = scan_src(
            "use ndarray::*;\n\
             pub fn a(x: ArrayView2<f32>, y: ArrayViewMutD<u8>, z: &mut [i64]) -> Array3<f64> { todo!() }\n\
             pub fn b(x: ndarray::ArrayView<'_, bool, Ix1>) -> ndarray::Array<u16, IxDyn> { todo!() }\n\
             pub fn owned_in(x: Array2<f32>) {}\n\
             pub fn view_out(x: ArrayView1<f32>) -> ArrayView1<f32> { x }\n\
             pub fn strings(x: ArrayView1<String>) {}\n",
        );
        assert_eq!(
            sigs(&m),
            vec![
                "a(x: NDArray[float32], y: NDArray[uint8], z: NDArray[int64]) -> NDArray[float64]",
                "b(x: NDArray[bool]) -> NDArray[uint16]",
            ]
        );
        let a = &m.functions[0];
        assert_eq!(
            a.params[0].ty,
            Type::Array {
                item: Box::new(Type::Float { bits: 32 }),
                ndim: Some(2),
                mutable: false
            }
        );
        assert_eq!(
            a.params[1].ty,
            Type::Array {
                item: Box::new(Type::Int {
                    signed: false,
                    bits: 8
                }),
                ndim: None,
                mutable: true
            }
        );
        assert_eq!(
            a.params[2].ty,
            Type::Array {
                item: Box::new(Type::Int {
                    signed: true,
                    bits: 64
                }),
                ndim: Some(1),
                mutable: true
            }
        );
        let why: Vec<String> = skips(&m)
            .into_iter()
            .map(|(n, _, r)| format!("{n}: {r}"))
            .collect();
        assert!(
            why[0].starts_with("owned_in: parameter `x`: `Array2<f32>`, an owned array"),
            "{why:?}"
        );
        assert!(
            why[1].starts_with("view_out: returns `ArrayView1<f32>`, a view"),
            "{why:?}"
        );
        assert!(
            why[2].contains("an array's items must be numbers or `bool`"),
            "{why:?}"
        );
    }

    #[test]
    fn every_m1_type() {
        let m = scan_src(
            "pub fn add(a: i64, b: i64) -> i64 { a + b }
pub fn flags(x: bool, y: u8, z: i16, w: u32, s: usize) -> bool { x }
pub fn ratio(a: f32, b: f64) -> f64 { 0.0 }
pub fn greet(name: &str, owned: String) -> String { String::new() }
pub fn checksum(data: &[u8], more: Vec<u8>) -> Vec<u8> { vec![] }
pub fn version() -> &'static str { \"1\" }
pub fn log(msg: &str) {}
pub fn unit() -> () {}
pub fn parse(s: &str) -> Result<f64, String> { Ok(0.0) }
pub fn save(path: &str) -> Result<(), std::io::Error> { Ok(()) }
",
        );
        assert_eq!(
            sigs(&m),
            vec![
                "add(a: int, b: int) -> int",
                "flags(x: bool, y: int, z: int, w: int, s: int) -> bool",
                "ratio(a: float, b: float) -> float",
                "greet(name: str, owned: str) -> str",
                "checksum(data: bytes, more: bytes) -> bytes",
                "version() -> str",
                "log(msg: str) -> None",
                "unit() -> None",
                "parse(s: str) -> float, raises antweft.NativeError",
                "save(path: str) -> None, raises antweft.NativeError",
            ]
        );
        assert!(m.skipped.is_empty(), "{:?}", m.skipped);
        // The generators need the exact Rust spelling.
        let greet = &m.functions[3];
        assert_eq!(greet.params[0].native, "&str");
        assert_eq!(greet.params[1].native, "String");
        assert_eq!(
            m.functions[8].native_result.as_deref(),
            Some("Result<f64, String>")
        );
    }

    #[test]
    fn gil_policy_is_computed() {
        let m = scan_src("pub fn add(a: i64, b: i64) -> i64 { a + b }\npub fn n(s: &str) -> usize { 0 }\n");
        assert_eq!(m.functions[0].gil.describe(), "keeps the GIL");
        assert_eq!(m.functions[1].gil.describe(), "releases the GIL from 16 KiB");
    }

    #[test]
    fn only_top_level_pub_fns_are_exported() {
        let m = scan_src(
            "fn private() {}
pub(crate) fn crate_only() {}
pub fn public() {}
",
        );
        assert_eq!(sigs(&m), vec!["public() -> None"]);
        assert!(m.skipped.is_empty());
    }

    #[test]
    fn skips_give_reasons_and_lines() {
        let m = scan_src(
            "pub fn ok(a: i64) -> i64 { a }
pub fn names(v: Vec<&str>) -> usize { 0 }
pub fn maybe(x: i64) -> Option<Option<i64>> { None }
pub fn generic<T: Copy>(x: T) -> T { x }
pub async fn later() {}
pub unsafe fn raw(p: *const u8) {}
pub fn borrowed(s: &str) -> &str { s }
pub fn mutate(buf: &mut String) {}
pub fn letter(c: char) {}
pub fn big(x: u128) {}
pub fn point(p: Point) {}
pub fn cb(f: fn(i64) -> i64) {}
pub fn pair((a, b): (i64, i64)) {}
pub fn by_ref(s: &String) {}
pub fn forever() -> ! { loop {} }
",
        );
        assert_eq!(sigs(&m), vec!["ok(a: int) -> int", "later() -> None"]);
        let got = skips(&m);
        let reasons: Vec<(&str, usize, &str)> =
            got.iter().map(|(n, l, r)| (n.as_str(), *l, r.as_str())).collect();
        assert_eq!(
            reasons,
            vec![
                (
                    "names",
                    2,
                    "parameter `v`: `Vec<&str>`: its items are `&str`, a reference, which a list or record can't hold"
                ),
                (
                    "maybe",
                    3,
                    "returns `Option<Option<i64>>`; an option inside an option can't be told apart in Python"
                ),
                (
                    "generic",
                    4,
                    "is generic; generic functions can't cross a C boundary"
                ),
                ("raw", 6, "is `unsafe`; Python can't uphold its safety conditions"),
                (
                    "borrowed",
                    7,
                    "returns `&str`, a borrowed value that can't outlive the call"
                ),
                (
                    "mutate",
                    8,
                    "parameter `buf`: `&mut String`; mutable references (in/out parameters) arrive later"
                ),
                (
                    "letter",
                    9,
                    "parameter `c`: `char`, which isn't in the type table yet"
                ),
                (
                    "big",
                    10,
                    "parameter `x`: `u128`; 128-bit integers can't cross the C ABI portably"
                ),
                (
                    "point",
                    11,
                    "parameter `p`: `Point`, which isn't defined in this file"
                ),
                (
                    "cb",
                    12,
                    "parameter `f`: `fn(i64) -> i64`, a Rust function pointer"
                ),
                ("pair", 13, "parameter `(a, b)` uses a pattern"),
                ("by_ref", 14, "parameter `s`: `&String`"),
                ("forever", 15, "returns `!` (never returns)"),
            ]
        );
        let by_ref = m.skipped.iter().find(|s| s.name == "by_ref").unwrap();
        assert_eq!(
            by_ref.hint.as_deref(),
            Some("take `&str` instead; it accepts every string")
        );
    }

    #[test]
    fn lists_options_records_and_enums() {
        let m = scan_src(
            "pub struct Point { pub x: f64, pub y: f64 }
pub struct Line { pub a: Point, pub b: Point, pub label: Option<String>, pub tags: Vec<String> }
pub enum Color { Red, Green = 5, Blue }
pub enum Sign { Minus = -1, Zero, Plus }
pub fn total(xs: &[f64]) -> f64 { 0.0 }
pub fn evens(n: usize) -> Vec<i64> { vec![] }
pub fn grid(rows: Vec<Vec<u32>>) -> usize { 0 }
pub fn find(names: &[String], key: &str) -> Option<usize> { None }
pub fn norm(p: Point) -> f64 { 0.0 }
pub fn norm_ref(p: &Point) -> f64 { 0.0 }
pub fn centroid(points: &[Point]) -> Option<Point> { None }
pub fn lines() -> Vec<Line> { vec![] }
pub fn paint(c: Color, s: Sign) -> Result<Color, String> { Ok(c) }
pub fn blobs(b: Vec<Vec<u8>>) -> Option<Vec<u8>> { None }
",
        );
        assert!(m.skipped.is_empty(), "{:?}", m.skipped);
        assert_eq!(
            sigs(&m),
            vec![
                "total(xs: list[float]) -> float",
                "evens(n: int) -> list[int]",
                "grid(rows: list[list[int]]) -> int",
                "find(names: list[str], key: str) -> int | None",
                "norm(p: Point) -> float",
                "norm_ref(p: Point) -> float",
                "centroid(points: list[Point]) -> Point | None",
                "lines() -> list[Line]",
                "paint(c: Color, s: Sign) -> Color, raises antweft.NativeError",
                "blobs(b: list[bytes]) -> bytes | None",
            ]
        );
        // Borrowed slices are zero-copy candidates; owned lists aren't.
        assert!(matches!(
            &m.functions[0].params[0].ty,
            Type::List { borrowed: true, .. }
        ));
        assert!(matches!(
            &m.functions[1].result,
            Some(Type::List { borrowed: false, .. })
        ));
        assert_eq!(m.functions[0].gil.describe(), "releases the GIL from 16 KiB");
        assert_eq!(
            m.functions[4].gil.describe(),
            "keeps the GIL",
            "a record of numbers is cheap"
        );
        // Definitions: fields with types and native spellings, enum values counted like Rust.
        let Type::Record(line) = &m.functions[7]
            .result
            .as_ref()
            .map(|r| match r {
                Type::List { item, .. } => (**item).clone(),
                _ => unreachable!(),
            })
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(line.line, 2);
        let fields: Vec<(String, String, String)> = line
            .fields
            .iter()
            .map(|f| (f.name.clone(), f.ty.python(), f.native.clone()))
            .collect();
        assert_eq!(
            fields,
            vec![
                ("a".into(), "Point".into(), "Point".into()),
                ("b".into(), "Point".into(), "Point".into()),
                ("label".into(), "str | None".into(), "Option<String>".into()),
                ("tags".into(), "list[str]".into(), "Vec<String>".into()),
            ]
        );
        let Type::Enum(color) = &m.functions[8].params[0].ty else {
            panic!()
        };
        let values: Vec<(&str, i64)> = color
            .variants
            .iter()
            .map(|v| (v.name.as_str(), v.value))
            .collect();
        assert_eq!(values, vec![("Red", 0), ("Green", 5), ("Blue", 6)]);
        let Type::Enum(sign) = &m.functions[8].params[1].ty else {
            panic!()
        };
        assert_eq!(
            sign.variants.iter().map(|v| v.value).collect::<Vec<_>>(),
            vec![-1, 0, 1]
        );
        let defs: Vec<String> = m
            .definitions()
            .iter()
            .map(|d| match d {
                antweft_core::Definition::Record(r) => r.name.clone(),
                antweft_core::Definition::Enum(e) => e.name.clone(),
            })
            .collect();
        assert_eq!(defs, vec!["Point", "Line", "Color", "Sign"]);
    }

    #[test]
    fn records_and_enums_that_cant_cross_say_why() {
        let m = scan_src(
            "pub struct Pair(pub i64, pub i64);
pub struct Unit;
pub struct Secret { pub a: i64, b: i64 }
pub struct Wrap<T> { pub v: T }
pub struct Node { pub v: i64, pub next: Option<Node> }
pub struct Borrow<'a> { pub s: &'a str }
struct Hidden { pub a: i64 }
pub enum Shape { Circle(f64), Square { side: f64 } }
pub enum Weird { A = 1 << 2 }
pub enum Empty {}
pub fn a(p: Pair) {}
pub fn b(u: Unit) {}
pub fn c(s: Secret) {}
pub fn d(w: Wrap<i64>) {}
pub fn e(n: Node) {}
pub fn f(b: Borrow) {}
pub fn g(h: Hidden) {}
pub fn h(s: Shape) {}
pub fn i(w: Weird) {}
pub fn j(e: Empty) {}
pub fn k(t: (i64, i64)) {}
pub fn l(a: [u8; 4]) {}
pub fn m(p: other::Point) {}
pub fn n(v: &[&str]) {}
",
        );
        assert!(m.functions.is_empty(), "{:?}", sigs(&m));
        let got: Vec<(String, String)> = m
            .skipped
            .iter()
            .map(|s| (s.name.clone(), s.reason.clone()))
            .collect();
        let want = [
            (
                "a",
                "parameter `p`: `Pair`, a tuple or unit struct; records need named fields",
            ),
            (
                "b",
                "parameter `u`: `Unit`, a tuple or unit struct; records need named fields",
            ),
            (
                "c",
                "parameter `s`: `Secret`: field `b` isn't `pub`, and records cross by copy, field by field",
            ),
            (
                "d",
                "parameter `w`: `Wrap`, a generic struct; records need concrete field types",
            ),
            (
                "e",
                "parameter `n`: `Node`: field `next`: `Option<Node>`: its value is `Node`, a record that contains itself",
            ),
            (
                "f",
                "parameter `b`: `Borrow`, a generic struct; records need concrete field types",
            ),
            ("g", "parameter `h`: `Hidden`, which isn't `pub`"),
            (
                "h",
                "parameter `s`: `Shape`, an enum whose variant `Circle` carries data; enums with data aren't supported yet",
            ),
            (
                "i",
                "parameter `w`: `Weird`: the value of `A` isn't a plain integer",
            ),
            ("j", "parameter `e`: `Empty`, an enum with no variants"),
            ("k", "parameter `t`: `(i64, i64)`; tuples aren't carried"),
            ("l", "parameter `a`: `[u8; 4]`; fixed-size arrays aren't carried"),
            (
                "m",
                "parameter `p`: `other::Point`, which isn't defined in this file",
            ),
            (
                "n",
                "parameter `v`: `&[&str]`: its items are `&str`, a reference, which a list or record can't hold",
            ),
        ];
        for (name, reason) in want {
            let found = got
                .iter()
                .find(|(n, _)| n == name)
                .unwrap_or_else(|| panic!("{name} not skipped: {got:?}"));
            assert!(
                found.1.starts_with(reason),
                "{name}: got {:?}, want {reason:?}",
                found.1
            );
        }
        let shape = m.skipped.iter().find(|s| s.name == "h").unwrap();
        assert!(shape.hint.as_deref().unwrap().contains("fieldless enums work"));
    }

    #[test]
    fn opt_out_comment_hides_a_function() {
        let m = scan_src(
            "// antweft: skip
pub fn hidden() {}

/// antweft: skip
pub fn also_hidden() {}

// antweft: skip
#[inline]
pub fn hidden_with_attr() {}

// an ordinary comment
pub fn shown() {}
",
        );
        assert_eq!(sigs(&m), vec!["shown() -> None"]);
    }

    #[test]
    fn gil_annotations_override_rule_7() {
        let m = scan_src(
            "// antweft: release-gil
pub fn simulate(steps: u64) -> f64 { 0.0 }

/// Sums quickly.
/// antweft: keep-gil
pub fn total(xs: &[f64]) -> f64 { 0.0 }

// antweft: skip-me-not
// antweft: keep-gil
#[inline]
pub fn count(s: &str) -> usize { 0 }

// antweft: keep-gil
// antweft: release-gil
pub fn confused(s: &str) -> usize { 0 }

// antweft: keep-gilt
pub fn plain(s: &str) -> usize { 0 }
",
        );
        let f = |n: &str| m.functions.iter().find(|f| f.name == n).unwrap();
        assert_eq!(f("simulate").gil, Gil::Release);
        assert_eq!(
            f("simulate").gil_text(),
            "releases the GIL (antweft: release-gil)"
        );
        assert_eq!(f("total").gil, Gil::Keep, "from the doc comment");
        assert_eq!(
            f("count").gil_text(),
            "keeps the GIL (antweft: keep-gil)",
            "anywhere in the comment block"
        );
        assert_eq!(f("confused").gil_mark, None);
        assert!(f("confused").warnings[0].contains("contradict each other"));
        assert_eq!(f("plain").gil_mark, None, "`keep-gilt` isn't `keep-gil`");
        assert!(matches!(f("plain").gil, Gil::ReleaseAtSize { .. }));
    }

    #[test]
    fn structs_with_private_fields_and_methods_are_classes() {
        let m = scan_src(
            "pub struct Counter { n: i64 }
impl Counter {
    pub fn new(start: i64) -> Self { Counter { n: start } }
    pub fn zero() -> Counter { Counter { n: 0 } }
    pub fn parse(s: &str) -> Result<Self, String> { Ok(Counter { n: 0 }) }
    pub fn version() -> &'static str { \"1\" }
    // antweft: release-gil
    pub fn add(&mut self, by: i64) -> i64 { self.n += by; self.n }
    pub fn get(&self) -> i64 { self.n }
    pub fn merge(&mut self, other: &Counter) {}
    pub fn copy_of(&self) -> Option<Counter> { None }
    pub fn consume(self) -> i64 { self.n }
    pub fn all(&self) -> Vec<Counter> { vec![] }
    fn private(&self) {}
}
impl std::fmt::Display for Counter {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { Ok(()) }
}
pub fn total(a: &Counter, b: &mut Counter) -> i64 { 0 }
pub fn steal(c: Counter) {}
pub struct Point { pub x: f64 }
impl Point { pub fn len(&self) -> f64 { 0.0 } }
pub struct Holder { pub c: Counter }
pub fn hold(h: Holder) {}
",
        );
        assert_eq!(m.classes.len(), 1);
        let c = &m.classes[0];
        assert_eq!(c.name, "Counter");
        assert_eq!(
            c.constructor.as_ref().map(|f| f.python_signature()).as_deref(),
            Some("new(start: int) -> Counter")
        );
        let statics: Vec<String> = c.statics.iter().map(|f| f.python_signature()).collect();
        assert_eq!(
            statics,
            vec![
                "zero() -> Counter",
                "parse(s: str) -> Counter, raises antweft.NativeError",
                "version() -> str"
            ]
        );
        let methods: Vec<(Receiver, String)> = c
            .methods
            .iter()
            .map(|m| (m.receiver, m.function.python_signature()))
            .collect();
        assert_eq!(
            methods,
            vec![
                (Receiver::Mut, "add(by: int) -> int".into()),
                (Receiver::Shared, "get() -> int".into()),
                (Receiver::Mut, "merge(other: Counter) -> None".into()),
                (Receiver::Shared, "copy_of() -> Counter | None".into()),
            ]
        );
        assert_eq!(
            c.methods[0].function.gil_mark,
            Some(antweft_core::GilMark::ReleaseGil)
        );
        assert_eq!(
            m.functions
                .iter()
                .map(|f| f.python_signature())
                .collect::<Vec<_>>(),
            vec!["total(a: Counter, b: Counter) -> int"]
        );
        assert_eq!(
            m.functions[0].params[1].ty,
            Type::Object {
                name: "Counter".into(),
                mutable: true
            }
        );
        let why: Vec<(String, String)> = m
            .skipped
            .iter()
            .map(|s| (s.name.clone(), s.reason.clone()))
            .collect();
        let reason = |n: &str| {
            why.iter()
                .find(|(name, _)| name == n)
                .map(|(_, r)| r.clone())
                .unwrap_or_default()
        };
        assert!(reason("Counter.consume").contains("by value"), "{why:?}");
        assert!(reason("Counter.all").contains("objects inside lists"), "{why:?}");
        assert!(reason("steal").contains("taken by value"), "{why:?}");
        assert!(reason("Point.len").contains("method of a record"), "{why:?}");
        assert!(reason("hold").contains("can't hold objects"), "{why:?}");
        assert!(
            !why.iter()
                .any(|(n, _)| n.contains("private") || n.contains("fmt")),
            "{why:?}"
        );
    }

    #[test]
    fn nested_modules_and_cfg_are_reported() {
        let m = scan_src(
            "pub struct Counter;
impl Counter {
    pub fn bump(&mut self) {}
    fn private(&self) {}
}
pub mod inner {
    pub fn deep() {}
}
#[cfg(feature = \"x\")]
pub fn optional() {}
",
        );
        let got: Vec<_> = skips(&m).into_iter().map(|(n, l, _)| (n, l)).collect();
        assert_eq!(
            got,
            vec![("inner::deep".to_string(), 7), ("optional".to_string(), 10),]
        );
    }

    #[test]
    fn wildcard_parameters_get_a_name() {
        let m = scan_src("pub fn ignore(_: i64, mut b: i64) -> i64 { b }\n");
        assert_eq!(sigs(&m), vec!["ignore(arg0: int, b: int) -> int"]);
    }

    #[test]
    fn syntax_errors_report_line_and_column() {
        let err = scan("fast", Path::new("fast.rs"), "pub fn ok() {}\npub fn broken( {\n").unwrap_err();
        assert_eq!(err.line, 2);
        assert!(err.column >= 1);
        assert!(!err.message.is_empty());
    }

    #[test]
    fn callbacks() {
        let m = scan_src(
            "pub fn apply(xs: &[i64], f: impl Fn(i64) -> i64) -> Vec<i64> { vec![] }
pub fn keep<F>(w: Vec<String>, f: F) -> usize where F: Fn(&str) -> bool { 0 }
pub fn each<F: FnMut(u32) + Send>(n: u32, f: F) {}
pub fn fold(xs: &[f64], f: &dyn Fn(f64, f64) -> f64) -> f64 { 0.0 }
pub fn kept(f: Box<dyn Fn(i64) -> i64 + 'static>) {}
pub fn stat(f: impl Fn(i64) -> i64 + 'static) {}
pub fn other<T: Clone>(x: T) {}
pub fn fallible(f: impl Fn() -> Result<i64, String>) {}
",
        );
        assert_eq!(
            sigs(&m),
            vec![
                "apply(xs: list[int], f: Callable[[int], int]) -> list[int]",
                "keep(w: list[str], f: Callable[[str], bool]) -> int",
                "each(n: int, f: Callable[[int], None]) -> None",
                "fold(xs: list[float], f: Callable[[float, float], float]) -> float",
            ]
        );
        let why = |name: &str| {
            m.skipped
                .iter()
                .find(|s| s.name == name)
                .map(|s| s.reason.clone())
                .unwrap_or_default()
        };
        assert!(why("kept").contains("keep after the call"), "{}", why("kept"));
        assert!(why("stat").contains("only during the call"), "{}", why("stat"));
        assert!(why("other").contains("generic"), "{}", why("other"));
        assert!(why("fallible").contains("Result"), "{}", why("fallible"));
        // A call taking a callback always releases the GIL (the GIL policy).
        assert!(
            m.functions.iter().all(|f| f.gil == antweft_core::Gil::Release),
            "{:?}",
            m.functions.iter().map(|f| &f.gil).collect::<Vec<_>>()
        );
    }
}
