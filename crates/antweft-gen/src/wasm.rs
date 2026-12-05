//! The Wasm target: from the same type core, a Rust file becomes a Wasm component and a
//! Python module with the same name, functions, records and enums as the native build.
//!
//! - [`wit_world`]: the component's WIT, from the type core (`Type::wit`).
//! - [`wasm_guest`]: a crate around the user's own crate, built for `wasm32-wasip2` with
//!   `wit-bindgen`; it converts between WIT's Rust types and the user's.
//! - [`wasm_python`]: the Python module, calling the component through `antweft._wasm`
//!   (wasmtime's component API).

use crate::{Names, quoted};
use antweft_core::{Definition, Function, Module, Type, kebab};
use std::fmt::Write;

/// The `wit-bindgen` the guest crates use.
pub const WIT_BINDGEN: &str = "0.46";

/// WIT's keywords, which an identifier can't be without escaping; such functions are left out.
const WIT_KEYWORDS: &[&str] = &[
    "as",
    "async",
    "bool",
    "borrow",
    "char",
    "constructor",
    "enum",
    "export",
    "f32",
    "f64",
    "flags",
    "from",
    "func",
    "future",
    "import",
    "include",
    "interface",
    "list",
    "option",
    "own",
    "package",
    "record",
    "resource",
    "result",
    "s16",
    "s32",
    "s64",
    "s8",
    "static",
    "stream",
    "string",
    "tuple",
    "type",
    "u16",
    "u32",
    "u64",
    "u8",
    "use",
    "variant",
    "with",
    "world",
];

/// Why `f` can't be part of the Wasm build yet, if it can't.
pub fn not_in_wasm(f: &Function) -> Option<String> {
    fn carried(t: &Type) -> bool {
        match t {
            Type::Bool | Type::Int { .. } | Type::Float { .. } | Type::String | Type::Bytes => true,
            Type::List { item, .. } => carried(item),
            Type::Option { some } => carried(some),
            Type::Result { ok, err } => ok.as_deref().is_none_or(carried) && carried(err),
            // Fixed-size array fields too: lists of their length, and arrays.
            Type::Record(r) => r.fields.iter().all(|f| carried(&f.ty)),
            // An array read, or made and returned: its shape and bytes (see `aw_nd_from`).
            Type::Array {
                mutable: false, item, ..
            } => carried(item),
            Type::Enum(_) => true,
            // A callback crosses as a slot number; the component calls the host back.
            Type::Callback { params, result } => {
                params.iter().all(|(t, _)| callback_value(t)) && result.as_deref().is_none_or(callback_value)
            }
            Type::Object { .. } | Type::Map { .. } | Type::Set { .. } | Type::Array { .. } => false,
        }
    }
    if f.params
        .iter()
        .any(|p| matches!(p.ty, Type::Array { mutable: true, .. }))
    {
        return Some(
            "it writes into an array, which a Wasm component can't: its memory is its own (return the array instead)"
                .into(),
        );
    }
    if f.params
        .iter()
        .any(|p| matches!(p.ty, Type::Callback { .. }) && !p.callback.is_context())
    {
        return Some("a plain C function pointer callback doesn't cross into Wasm".into());
    }
    if WIT_KEYWORDS.contains(&kebab(&f.name).as_str()) {
        return Some(format!("its name `{}` is a WIT keyword", f.name));
    }
    if f.is_async {
        return Some("`async fn`s don't cross into Wasm yet".into());
    }
    let bad = f
        .params
        .iter()
        .map(|p| &p.ty)
        .chain(f.result.as_ref())
        .find(|t| !carried(t));
    bad.map(|t| {
        format!(
            "`{}` doesn't cross into Wasm yet (objects, callbacks, dicts and sets come later)",
            t.python()
        )
    })
}

/// A Rust class the Wasm build carries, as a WIT resource: a plain constructor returning it, and
/// the methods and static functions whose types are WIT's own (no records, enums or objects).
pub struct WasmClass<'a> {
    pub class: &'a antweft_core::Class,
    pub ctor: &'a Function,
    pub methods: Vec<&'a antweft_core::Method>,
    pub statics: Vec<&'a Function>,
}

/// Bool, numbers, strings, bytes, and lists and options of them.
fn plain_wit(t: &Type) -> bool {
    match t {
        Type::Bool | Type::Int { .. } | Type::Float { .. } | Type::String | Type::Bytes => true,
        Type::List { item, .. } => plain_wit(item),
        Type::Option { some } => plain_wit(some),
        Type::Array {
            mutable: false, item, ..
        } => plain_wit(item),
        _ => false,
    }
}

/// What a Wasm callback takes and returns: numbers, bool and strings.
fn callback_value(t: &Type) -> bool {
    matches!(
        t,
        Type::Bool | Type::Int { .. } | Type::Float { .. } | Type::String
    )
}

/// The distinct callback signatures the functions take, in order: `callback-<index>` imports.
pub fn callback_sigs(functions: &[&Function]) -> Vec<(Vec<Type>, Option<Type>)> {
    let mut out: Vec<(Vec<Type>, Option<Type>)> = Vec::new();
    for f in functions {
        for p in &f.params {
            if let Type::Callback { params, result } = &p.ty {
                let sig = (
                    params.iter().map(|(t, _)| t.clone()).collect(),
                    result.as_deref().cloned(),
                );
                if !out.contains(&sig) {
                    out.push(sig);
                }
            }
        }
    }
    out
}

fn plain_signature(f: &Function) -> bool {
    !WIT_KEYWORDS.contains(&kebab(&f.name).as_str())
        && f.params.iter().all(|p| plain_wit(&p.ty))
        && f.result.as_ref().is_none_or(plain_wit)
        && antweft_gen_free_ok(f)
}

/// Functions taking a callback or a usize keep to the plain path (callbacks don't cross yet).
fn antweft_gen_free_ok(f: &Function) -> bool {
    f.params.iter().all(|p| !matches!(p.ty, Type::Callback { .. }))
}

/// The module's classes the Wasm build carries (Rust only).
pub fn wasm_classes(module: &Module) -> Vec<WasmClass<'_>> {
    if module.lang != antweft_core::Lang::Rust {
        return Vec::new();
    }
    module
        .classes
        .iter()
        .filter_map(|c| {
            let ctor = c.constructor.as_ref()?;
            let returns_self = matches!(&ctor.result, Some(Type::Object { name, .. }) if *name == c.name);
            if !returns_self || !ctor.params.iter().all(|p| plain_wit(&p.ty)) {
                return None;
            }
            Some(WasmClass {
                class: c,
                ctor,
                methods: c
                    .methods
                    .iter()
                    .filter(|m| plain_signature(&m.function))
                    .collect(),
                statics: c.statics.iter().filter(|f| plain_signature(f)).collect(),
            })
        })
        .collect()
}

/// The module's functions the Wasm build carries.
pub fn wasm_functions(module: &Module) -> Vec<&Function> {
    crate::buildable(&module.functions)
        .into_iter()
        .filter(|f| not_in_wasm(f).is_none())
        .collect()
}

/// The records and enums those functions use, dependencies first.
fn definitions<'a>(module: &'a Module, functions: &[&Function]) -> Vec<Definition<'a>> {
    let names: std::collections::HashSet<String> = {
        let mut types = Vec::new();
        for f in functions {
            for t in f.params.iter().map(|p| &p.ty).chain(f.result.as_ref()) {
                crate::compound_types(t, &mut types);
            }
        }
        types
            .iter()
            .filter_map(|t| match t {
                Type::Record(r) => Some(r.name.clone()),
                Type::Enum(e) => Some(e.name.clone()),
                _ => None,
            })
            .collect()
    };
    module
        .definitions()
        .into_iter()
        .filter(|d| match d {
            Definition::Record(r) => names.contains(&r.name),
            Definition::Enum(e) => names.contains(&e.name),
        })
        .collect()
}

/// `point` → `Point`, `packet-meta` → `PacketMeta`: the Rust name `wit-bindgen` gives a WIT name.
fn camel(wit_name: &str) -> String {
    wit_name
        .split('-')
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
        })
        .collect()
}

/// `risk-score` → `risk_score`: the Rust field and function name `wit-bindgen` gives.
fn snake(wit_name: &str) -> String {
    wit_name.replace('-', "_")
}

/// The component's WIT world.
pub fn wit_world(names: &Names, module: &Module) -> String {
    let functions = wasm_functions(module);
    let world = kebab(&names.module);
    let mut s = format!(
        "// Generated by Antweft from {}.\npackage antweft:{world};\n\n",
        module.path.display()
    );
    // Classes are resources, which live in an interface.
    let classes = wasm_classes(module);
    if !classes.is_empty() {
        s.push_str("interface classes {\n");
        for k in &classes {
            let _ = writeln!(s, "  resource {} {{", kebab(&k.class.name));
            let wit_params = |f: &Function| {
                f.params
                    .iter()
                    .map(|p| format!("{}: {}", kebab(&p.name), p.ty.wit()))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let wit_ret = |f: &Function| {
                f.result
                    .as_ref()
                    .map_or(String::new(), |t| format!(" -> {}", t.wit()))
            };
            let _ = writeln!(s, "    constructor({});", wit_params(k.ctor));
            for m in &k.methods {
                let _ = writeln!(
                    s,
                    "    {}: func({}){};",
                    kebab(&m.function.name),
                    wit_params(&m.function),
                    wit_ret(&m.function)
                );
            }
            for f in &k.statics {
                let _ = writeln!(
                    s,
                    "    {}: static func({}){};",
                    kebab(&f.name),
                    wit_params(f),
                    wit_ret(f)
                );
            }
            s.push_str("  }\n");
        }
        s.push_str("}\n\n");
    }
    let _ = writeln!(s, "world {world} {{");
    if !classes.is_empty() {
        s.push_str("  export classes;\n");
    }
    for d in definitions(module, &functions) {
        match d {
            Definition::Record(r) => {
                let fields: Vec<String> = r
                    .fields
                    .iter()
                    .map(|f| format!("{}: {}", kebab(&f.name), f.ty.wit()))
                    .collect();
                let _ = writeln!(s, "  record {} {{ {} }}", kebab(&r.name), fields.join(", "));
            }
            Definition::Enum(e) => {
                let cases: Vec<String> = e.variants.iter().map(|v| kebab(&v.name)).collect();
                let _ = writeln!(s, "  enum {} {{ {} }}", kebab(&e.name), cases.join(", "));
            }
        }
    }
    // Callbacks: one host import per signature, called with the slot Python filled.
    for (i, (ps, r)) in callback_sigs(&functions).iter().enumerate() {
        let mut params = vec!["slot: u32".to_string()];
        params.extend(ps.iter().enumerate().map(|(k, t)| format!("a{k}: {}", t.wit())));
        let ret = r.as_ref().map_or(String::new(), |t| format!(" -> {}", t.wit()));
        let _ = writeln!(s, "  import callback-n{i}: func({}){ret};", params.join(", "));
    }
    for f in functions {
        let params: Vec<String> = f
            .params
            .iter()
            .map(|p| {
                let wit = if matches!(p.ty, Type::Callback { .. }) {
                    "u32".to_string()
                } else {
                    p.ty.wit()
                };
                format!("{}: {wit}", kebab(&p.name))
            })
            .collect();
        let ret = f
            .result
            .as_ref()
            .map_or(String::new(), |t| format!(" -> {}", t.wit()));
        let _ = writeln!(
            s,
            "  export {}: func({}){ret};",
            kebab(&f.name),
            params.join(", ")
        );
    }
    s.push_str("}\n");
    s
}

/// A WIT value (`expr`, of `wit-bindgen`'s type for `t`) as the user's owned type.
fn to_user(expr: &str, t: &Type) -> String {
    match t {
        // A view of the array made from the host's shape and bytes (alive for the call).
        Type::Array { item, ndim, .. } => {
            format!(
                "aw_nd_from::<{}, {}>({expr}).view()",
                wit_rust_type(item),
                nd_dim(*ndim)
            )
        }
        Type::Record(r) => format!("<user::{}>::from({expr})", r.name),
        Type::Enum(e) => format!("<user::{}>::from({expr})", e.name),
        Type::List { item, .. } if needs_conversion(item) => {
            format!(
                "{expr}.into_iter().map(|x| {}).collect::<Vec<_>>()",
                to_user("x", item)
            )
        }
        Type::Option { some } if needs_conversion(some) => format!("{expr}.map(|x| {})", to_user("x", some)),
        _ => expr.to_string(),
    }
}

/// A user value (`expr`, of the user's type for `t`) as `wit-bindgen`'s type.
fn from_user(expr: &str, t: &Type) -> String {
    match t {
        Type::Array { .. } => format!("aw_nd_to({expr})"),
        Type::Record(r) => format!("{}::from({expr})", camel(&kebab(&r.name))),
        Type::Enum(e) => format!("{}::from({expr})", camel(&kebab(&e.name))),
        Type::List { item, .. } if needs_conversion(item) => {
            format!(
                "{expr}.into_iter().map(|x| {}).collect::<Vec<_>>()",
                from_user("x", item)
            )
        }
        Type::Option { some } if needs_conversion(some) => {
            format!("{expr}.map(|x| {})", from_user("x", some))
        }
        // A Rust `Err(e)` crosses as its `Display` text, as in the native build.
        Type::Result { ok, .. } => {
            let ok = match ok.as_deref() {
                Some(t) if needs_conversion(t) => format!(".map(|v| {})", from_user("v", t)),
                _ => String::new(),
            };
            format!("{expr}{ok}.map_err(|e| e.to_string())")
        }
        _ => expr.to_string(),
    }
}

fn needs_conversion(t: &Type) -> bool {
    match t {
        Type::Record(_) | Type::Enum(_) | Type::Result { .. } | Type::Array { .. } => true,
        Type::List { item, .. } => needs_conversion(item),
        Type::Option { some } => needs_conversion(some),
        _ => false,
    }
}

/// The guest crate around the user's crate: `(Cargo.toml, src/lib.rs)`. `user_dir` is the
/// user crate's folder, relative to the guest's.
pub fn wasm_guest(names: &Names, module: &Module, user_dir: &str, deps: Option<&str>) -> (String, String) {
    wasm_guest_on(names, module, &names.user_crate, &format!("../{user_dir}"), deps)
}

/// [`wasm_guest`] over any user crate: `package` is its Cargo package name and `path` its folder
/// (a crate folder with its own `Cargo.toml`).
pub fn wasm_guest_on(
    names: &Names,
    module: &Module,
    package: &str,
    path: &str,
    deps: Option<&str>,
) -> (String, String) {
    let functions = wasm_functions(module);
    // Arrays: the guest names the user's own `ndarray` (the version in their dependencies).
    let ndarray = wasm_uses_arrays(module, &functions).then(|| {
        deps.and_then(|d| crate::rust::dependency_line(d, "ndarray"))
            .unwrap_or_else(|| "ndarray = \"0.16\"".into())
    });
    let mut manifest = format!(
        "# Generated by Antweft. Don't edit: it's rewritten on every build.\n\
         [package]\nname = {}\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n\
         [lib]\npath = \"lib.rs\"\ncrate-type = [\"cdylib\"]\n\n\
         [dependencies]\nwit-bindgen = \"{WIT_BINDGEN}\"\nuser = {{ package = {}, path = {} }}\n",
        quoted(&format!("antweft-wasm-{}", names.module)),
        quoted(package),
        quoted(&path.replace('\\', "/")),
    );
    if let Some(line) = &ndarray {
        manifest.push_str(line);
        manifest.push('\n');
    }
    let world = kebab(&names.module);
    let mut s = format!(
        "// Generated by Antweft. Don't edit: it's rewritten on every build.\n\
         wit_bindgen::generate!({{ world: {}, path: \"world.wit\" }});\n\nuse user as user;\n\n",
        quoted(&world)
    );
    // Conversions between the user's records and enums and wit-bindgen's, both ways.
    for d in definitions(module, &functions) {
        match d {
            Definition::Record(r) => {
                let w = camel(&kebab(&r.name));
                let to: Vec<String> = r
                    .fields
                    .iter()
                    .map(|f| {
                        let v = format!("v.{}", snake(&kebab(&f.name)));
                        let value = match (&f.ty, f.len) {
                            // A fixed-size array: its items (the host checked how many).
                            (Type::List { .. }, Some(n)) => {
                                format!("<[_; {n}]>::try_from({v}).expect(\"the host sent {n} items\")")
                            }
                            (Type::Array { item, .. }, None) => {
                                format!("aw_fixed_from::<{}, {}>({v})", f.native, wit_rust_type(item))
                            }
                            (t, _) => to_user(&v, t),
                        };
                        format!("{}: {value}", f.name)
                    })
                    .collect();
                let from: Vec<String> = r
                    .fields
                    .iter()
                    .map(|f| {
                        let v = format!("v.{}", f.name);
                        let value = match (&f.ty, f.len) {
                            (Type::List { .. }, Some(_)) => format!("{v}.to_vec()"),
                            (Type::Array { item, .. }, None) => format!(
                                "aw_fixed_to::<{}, {}>({v}, &[{}])",
                                f.native,
                                wit_rust_type(item),
                                f.shape
                                    .iter()
                                    .map(|d| format!("{d}u64"))
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                            (t, _) => from_user(&v, t),
                        };
                        format!("{}: {value}", snake(&kebab(&f.name)))
                    })
                    .collect();
                let _ = writeln!(
                    s,
                    "impl From<{w}> for user::{n} {{\n    fn from(v: {w}) -> Self {{\n        user::{n} {{ {} }}\n    }}\n}}\n\
                     impl From<user::{n}> for {w} {{\n    fn from(v: user::{n}) -> Self {{\n        {w} {{ {} }}\n    }}\n}}\n",
                    to.join(", "),
                    from.join(", "),
                    n = r.name
                );
            }
            Definition::Enum(e) => {
                let w = camel(&kebab(&e.name));
                let to: Vec<String> = e
                    .variants
                    .iter()
                    .map(|v| format!("{w}::{} => user::{}::{}", camel(&kebab(&v.name)), e.name, v.name))
                    .collect();
                let from: Vec<String> = e
                    .variants
                    .iter()
                    .map(|v| format!("user::{}::{} => {w}::{}", e.name, v.name, camel(&kebab(&v.name))))
                    .collect();
                let _ = writeln!(
                    s,
                    "impl From<{w}> for user::{n} {{\n    fn from(v: {w}) -> Self {{\n        match v {{ {} }}\n    }}\n}}\n\
                     impl From<user::{n}> for {w} {{\n    fn from(v: user::{n}) -> Self {{\n        match v {{ {} }}\n    }}\n}}\n",
                    to.join(", "),
                    from.join(", "),
                    n = e.name
                );
            }
        }
    }
    s.push_str(GUEST_ITEMS);
    if ndarray.is_some() {
        s.push_str(GUEST_ARRAYS);
    }
    let _ = writeln!(s, "struct Component;\n");
    // The user's traits in scope, for trait methods; a glob import gives way to every name here.
    s.push_str("#[allow(unused_imports)]\nuse user::*;\n\n");
    let sigs = callback_sigs(&functions);
    if !functions.is_empty() {
        s.push_str("impl Guest for Component {\n");
        for f in &functions {
            let callee = match &f.native_name {
                Some(call) => format!("user::{call}"),
                None => format!("user::{}", f.name),
            };
            s.push_str(&guest_fn(f, &snake(&kebab(&f.name)), "", &callee, &sigs));
        }
        s.push_str("}\n");
    }
    // Classes: each a resource wrapping the user's object.
    let classes = wasm_classes(module);
    if !classes.is_empty() {
        let _ = writeln!(
            s,
            "\nuse exports::antweft::{}::classes as aw_classes;\n",
            snake(&world)
        );
        let types: Vec<String> = classes
            .iter()
            .map(|k| format!("    type {} = Aw{};", camel(&kebab(&k.class.name)), k.class.name))
            .collect();
        let _ = writeln!(
            s,
            "impl aw_classes::Guest for Component {{\n{}\n}}",
            types.join("\n")
        );
        for k in &classes {
            let n = &k.class.name;
            let w = camel(&kebab(n));
            let _ = writeln!(s, "\npub struct Aw{n}(::std::cell::RefCell<user::{n}>);\n");
            let _ = writeln!(s, "impl aw_classes::Guest{w} for Aw{n} {{");
            // The constructor wraps the new object.
            let (params, args) = guest_args(k.ctor, &[]);
            let _ = writeln!(
                s,
                "    fn new({}) -> Self {{\n        Aw{n}(::std::cell::RefCell::new(user::{n}::{}({})))\n    }}",
                params.join(", "),
                k.ctor.name,
                args.join(", ")
            );
            for m in &k.methods {
                let borrow = match m.receiver {
                    antweft_core::Receiver::Mut => "borrow_mut",
                    _ => "borrow",
                };
                let target = format!("self.0.{borrow}().{}", m.function.name);
                s.push_str(&guest_fn(
                    &m.function,
                    &snake(&kebab(&m.function.name)),
                    "&self",
                    &target,
                    &[],
                ));
            }
            for f in &k.statics {
                s.push_str(&guest_fn(
                    f,
                    &snake(&kebab(&f.name)),
                    "",
                    &format!("user::{n}::{}", f.name),
                    &[],
                ));
            }
            s.push_str("}\n");
        }
    }
    s.push_str("\nexport!(Component);\n");
    (manifest, s)
}

/// A guest function's parameters (as `wit-bindgen` gives them) and the arguments the user's
/// function takes.
fn guest_args(f: &Function, sigs: &[(Vec<Type>, Option<Type>)]) -> (Vec<String>, Vec<String>) {
    let params = f
        .params
        .iter()
        .map(|p| {
            let t = if matches!(p.ty, Type::Callback { .. }) {
                "u32".to_string()
            } else {
                wit_rust_type(&p.ty)
            };
            format!("{}: {t}", snake(&kebab(&p.name)))
        })
        .collect();
    let args = f
        .params
        .iter()
        .map(|p| {
            // A callback: a closure calling the host's import with the slot.
            if let Type::Callback { params, result } = &p.ty {
                let sig = (
                    params.iter().map(|(t, _)| t.clone()).collect::<Vec<_>>(),
                    result.as_deref().cloned(),
                );
                let i = sigs.iter().position(|s| *s == sig).expect("listed");
                let names: Vec<String> = (0..params.len()).map(|k| format!("a{k}")).collect();
                let pass: Vec<String> = params
                    .iter()
                    .enumerate()
                    .map(|(k, (t, _))| {
                        if *t == Type::String {
                            format!("::core::convert::AsRef::<str>::as_ref(&a{k})")
                        } else {
                            format!("a{k} as _")
                        }
                    })
                    .collect();
                let slot = snake(&kebab(&p.name));
                let mut call_args = vec![slot.clone()];
                call_args.extend(pass);
                let cast = if result
                    .as_deref()
                    .is_some_and(|t| matches!(t, Type::Int { .. } | Type::Float { .. }))
                {
                    " as _"
                } else {
                    ""
                };
                let closure = format!(
                    "move |{}| callback_n{i}({}){cast}",
                    names.join(", "),
                    call_args.join(", ")
                );
                return if p.native.trim_start().starts_with('&') {
                    format!("&({closure})")
                } else {
                    closure
                };
            }
            let owned = to_user(&snake(&kebab(&p.name)), &p.ty);
            let native = p.native.replace(' ', "");
            // `usize` is 32 bits in Wasm: a value that doesn't fit traps (antweft.RustPanic).
            if native == "usize" || native == "isize" {
                return format!("{owned}.try_into().expect(\"the value doesn't fit in a Wasm {native}\")");
            }
            if native.starts_with("Option<&") {
                format!("({owned}).as_deref()")
            } else if native.starts_with('&') {
                format!("&{owned}")
            } else {
                owned
            }
        })
        .collect();
    (params, args)
}

/// One guest function, `name`, calling `target(args)` (`receiver` is `&self` for a method).
fn guest_fn(
    f: &Function,
    name: &str,
    receiver: &str,
    target: &str,
    sigs: &[(Vec<Type>, Option<Type>)],
) -> String {
    let (params, args) = guest_args(f, sigs);
    let mut all: Vec<String> = Vec::new();
    if !receiver.is_empty() {
        all.push(receiver.to_string());
    }
    all.extend(params);
    let call = format!("{target}({})", args.join(", "));
    // An `impl Iterator` result is collected.
    let call = if f
        .native_result
        .as_deref()
        .is_some_and(|r| r.trim_start().starts_with("impl "))
    {
        format!("{call}.collect::<Vec<_>>()")
    } else {
        call
    };
    let ret = f
        .result
        .as_ref()
        .map_or(String::new(), |t| format!(" -> {}", wit_rust_type(t)));
    let body = match (&f.result, f.native_result.as_deref().map(str::trim)) {
        // `usize` is 32 bits in Wasm and 64 in the type core: widen it.
        (Some(_), Some("usize" | "isize")) => format!("{call} as _"),
        (Some(t), _) => from_user(&call, t),
        (None, _) => format!("{call};"),
    };
    format!(
        "    fn {name}({}){ret} {{\n        {body}\n    }}\n",
        all.join(", ")
    )
}

/// `wit-bindgen`'s Rust type for `t`.
fn wit_rust_type(t: &Type) -> String {
    match t {
        Type::Bool => "bool".into(),
        Type::Int { signed, bits } => format!("{}{bits}", if *signed { "i" } else { "u" }),
        Type::Float { bits } => format!("f{bits}"),
        Type::String => "String".into(),
        Type::Bytes => "Vec<u8>".into(),
        Type::List { item, .. } => format!("Vec<{}>", wit_rust_type(item)),
        Type::Option { some } => format!("Option<{}>", wit_rust_type(some)),
        Type::Result { ok, err } => format!(
            "Result<{}, {}>",
            ok.as_deref().map_or("()".into(), wit_rust_type),
            wit_rust_type(err)
        ),
        Type::Record(r) => camel(&kebab(&r.name)),
        Type::Enum(e) => camel(&kebab(&e.name)),
        Type::Array { .. } => "(Vec<u64>, Vec<u8>)".into(),
        other => unreachable!("not carried into Wasm: {other:?}"),
    }
}

/// `ndarray`'s dimension type for `ndim` dimensions (`IxDyn` for any).
fn nd_dim(ndim: Option<u8>) -> String {
    ndim.map_or("::ndarray::IxDyn".to_string(), |n| format!("::ndarray::Ix{n}"))
}

/// Arrays in the guest: built from and turned into their shape and little-endian bytes. A
/// record's fixed-size array fields use the same bytes.
const GUEST_ITEMS: &str = r#"
/// An array item as little-endian bytes (Wasm's own order).
trait AwItem: Sized + Copy {
    const N: usize;
    fn get(b: &[u8]) -> Self;
    fn put(self, out: &mut Vec<u8>);
}
macro_rules! aw_item {
    ($($t:ty),*) => {$(
        impl AwItem for $t {
            const N: usize = std::mem::size_of::<$t>();
            fn get(b: &[u8]) -> Self { <$t>::from_le_bytes(b.try_into().expect("whole items")) }
            fn put(self, out: &mut Vec<u8>) { out.extend_from_slice(&self.to_le_bytes()) }
        }
    )*};
}
aw_item!(i8, i16, i32, i64, u8, u16, u32, u64, f32, f64);
impl AwItem for bool {
    const N: usize = 1;
    fn get(b: &[u8]) -> Self { b[0] != 0 }
    fn put(self, out: &mut Vec<u8>) { out.push(self as u8) }
}
/// A fixed-size array field (`[[f32; 3]; 4]`) from the host's bytes, which it checked.
#[allow(dead_code)]
fn aw_fixed_from<A: Copy, T: AwItem>(a: (Vec<u64>, Vec<u8>)) -> A {
    let n = std::mem::size_of::<A>() / std::mem::size_of::<T>();
    let v: Vec<T> = a.1.chunks_exact(T::N).map(T::get).collect();
    assert_eq!(v.len(), n, "the host sent {} items for {}", v.len(), n);
    let mut out = std::mem::MaybeUninit::<A>::zeroed();
    // SAFETY: `A` is a nested array of `T`: `n` of them, one after another.
    unsafe {
        std::ptr::copy_nonoverlapping(v.as_ptr(), out.as_mut_ptr() as *mut T, n);
        out.assume_init()
    }
}
/// A fixed-size array field as its shape and bytes.
#[allow(dead_code)]
fn aw_fixed_to<A: Copy, T: AwItem>(a: A, shape: &[u64]) -> (Vec<u64>, Vec<u8>) {
    let n = std::mem::size_of::<A>() / std::mem::size_of::<T>();
    // SAFETY: as above.
    let items = unsafe { std::slice::from_raw_parts(&a as *const A as *const T, n) };
    let mut out = Vec::with_capacity(n * T::N);
    for x in items {
        x.put(&mut out);
    }
    (shape.to_vec(), out)
}
"#;

/// The guest's `ndarray` conversions, for functions taking or returning arrays.
const GUEST_ARRAYS: &str = r#"
/// An array argument from the host's shape and bytes (it checked the item type and dimensions).
fn aw_nd_from<T: AwItem, D: ::ndarray::Dimension>(a: (Vec<u64>, Vec<u8>)) -> ::ndarray::Array<T, D> {
    let shape: Vec<usize> = a.0.iter().map(|&d| d as usize).collect();
    let v: Vec<T> = a.1.chunks_exact(T::N).map(T::get).collect();
    ::ndarray::Array::from_shape_vec(::ndarray::IxDyn(&shape), v)
        .expect("the host sent a whole array")
        .into_dimensionality::<D>()
        .expect("the host checked the number of dimensions")
}
/// An array result as its shape and bytes, in row-major order.
fn aw_nd_to<T: AwItem, D: ::ndarray::Dimension>(a: ::ndarray::Array<T, D>) -> (Vec<u64>, Vec<u8>) {
    let shape = a.shape().iter().map(|&d| d as u64).collect();
    let mut out = Vec::with_capacity(a.len() * T::N);
    for x in a.iter() {
        x.put(&mut out);
    }
    (shape, out)
}
"#;

/// Does the Wasm build of `module` pass arrays (so the guest needs `ndarray`)?
fn wasm_uses_arrays(module: &Module, functions: &[&Function]) -> bool {
    let has = |f: &Function| {
        f.params.iter().map(|p| &p.ty).chain(f.result.as_ref()).any(|t| {
            matches!(t, Type::Array { .. })
                || matches!(t, Type::Result { ok: Some(o), .. } if matches!(**o, Type::Array { .. }))
        })
    };
    functions.iter().any(|f| has(f))
        || wasm_classes(module).iter().any(|k| {
            has(k.ctor) || k.methods.iter().any(|m| has(&m.function)) || k.statics.iter().any(|f| has(f))
        })
}

/// A Python literal describing `t` for `antweft._wasm`'s converters.
fn py_desc(t: &Type) -> String {
    match t {
        Type::Bool | Type::Int { .. } | Type::Float { .. } => "('num',)".into(),
        Type::String => "('str',)".into(),
        Type::Bytes => "('bytes',)".into(),
        Type::List { item, .. } => format!("('list', {})", py_desc(item)),
        Type::Option { some } => format!("('opt', {})", py_desc(some)),
        Type::Result { ok, .. } => format!("('result', {})", ok.as_deref().map_or("None".into(), py_desc)),
        Type::Record(r) => format!("('rec', {})", r.name),
        Type::Array { item, ndim, .. } => format!(
            "('arr', {}, {})",
            quoted(&item.numpy_dtype()),
            ndim.map_or("None".into(), |n| n.to_string())
        ),
        Type::Enum(e) => format!("('enum', {})", e.name),
        Type::Callback { .. } => "('cb',)".into(),
        other => unreachable!("not carried into Wasm: {other:?}"),
    }
}

/// The Python module for the component: the same API as the native build.
pub fn wasm_python(names: &Names, module: &Module) -> String {
    let functions = wasm_functions(module);
    let path = module.path.to_string_lossy().replace('\\', "/");
    let mut s = format!(
        "\"\"\"Built by Antweft from {path}, as a Wasm component (`antweft run --wasm`).\"\"\"\n\n\
         import dataclasses as _dc\nimport enum as _enum\n\nfrom antweft import _wasm\n\n\
         _c = _wasm.Component(__file__, {}, {}, [{}])\n\n",
        quoted(&format!("{}.wasm", names.module)),
        quoted(&format!("antweft:{}/classes", kebab(&names.module))),
        callback_sigs(&functions)
            .iter()
            .map(|(ps, r)| {
                let zero = match r {
                    None => "None",
                    Some(Type::Float { .. }) => "0.0",
                    Some(Type::Bool) => "False",
                    Some(Type::String) => "''",
                    Some(_) => "0",
                };
                format!(
                    "([{}], {}, {zero})",
                    ps.iter().map(py_desc).collect::<Vec<_>>().join(", "),
                    r.as_ref().map_or("None".into(), py_desc)
                )
            })
            .collect::<Vec<_>>()
            .join(", ")
    );
    for d in definitions(module, &functions) {
        match d {
            Definition::Record(r) => {
                // A record holding arrays compares by value and isn't hashable, as natively.
                let arrays = r.fields.iter().any(|f| !f.shape.is_empty());
                let _ = writeln!(
                    s,
                    "\n@_dc.dataclass(frozen=True{})\nclass {}:",
                    if arrays { ", eq=False" } else { "" },
                    r.name
                );
                for f in &r.fields {
                    let ann = if f.shape.is_empty() {
                        f.ty.python()
                    } else {
                        "object".into()
                    };
                    let _ = writeln!(s, "    {}: {ann}", f.name);
                }
                if arrays {
                    s.push_str("    __hash__ = None\n    __eq__ = _wasm.records_equal\n");
                }
                let fields: Vec<String> = r
                    .fields
                    .iter()
                    .map(|f| {
                        let desc = match (&f.ty, f.len) {
                            (Type::List { item, .. }, Some(n)) => {
                                format!("('fixed', {}, {n})", py_desc(item))
                            }
                            (Type::Array { item, .. }, None) => format!(
                                "('arr', {}, {}, ({},))",
                                quoted(&item.numpy_dtype()),
                                f.shape.len(),
                                f.shape
                                    .iter()
                                    .map(|d| d.to_string())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                            (t, _) => py_desc(t),
                        };
                        format!("({}, {}, {desc})", quoted(&f.name), quoted(&kebab(&f.name)))
                    })
                    .collect();
                let _ = writeln!(s, "\n\n{}._aw_fields = [{}]\n", r.name, fields.join(", "));
            }
            Definition::Enum(e) => {
                let _ = writeln!(s, "\nclass {}(_enum.IntEnum):", e.name);
                for v in &e.variants {
                    let _ = writeln!(s, "    {} = {}", v.name, v.value);
                }
                let cases: Vec<String> = e
                    .variants
                    .iter()
                    .map(|v| format!("{}: {}", quoted(&v.name), quoted(&kebab(&v.name))))
                    .collect();
                let _ = writeln!(s, "\n\n{}._aw_cases = {{{}}}\n", e.name, cases.join(", "));
            }
        }
    }
    // Classes: each object holds a resource of the component.
    for k in wasm_classes(module) {
        let n = &k.class.name;
        let res = kebab(n);
        let tuple = |ps: &[String]| {
            if ps.is_empty() {
                "()".to_string()
            } else {
                format!("({},)", ps.join(", "))
            }
        };
        let names_of = |f: &Function| f.params.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        let descs_of = |f: &Function| {
            f.params
                .iter()
                .map(|p| py_desc(&p.ty))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let ret_of = |f: &Function| f.result.as_ref().map_or("None".into(), py_desc);
        let cps = names_of(k.ctor);
        let mut self_ps = vec!["self".to_string()];
        self_ps.extend(cps.iter().cloned());
        let _ = writeln!(
            s,
            "\nclass {n}:\n    {doc}\n\n    def __init__({}):\n        self._aw = _c.construct({}, [{}], {})\n",
            self_ps.join(", "),
            quoted(&res),
            descs_of(k.ctor),
            tuple(&cps),
            doc = quoted(&format!(
                "A {n} in the Wasm component. Free it with close() or a `with` block, or let it be collected."
            )),
        );
        for m in &k.methods {
            let f = &m.function;
            let ps = names_of(f);
            let mut sig = vec!["self".to_string()];
            sig.extend(ps.iter().cloned());
            let _ = writeln!(
                s,
                "    def {}({}):\n        return _c.method(self._aw, {}, {}, [{}], {}, {})\n",
                f.name,
                sig.join(", "),
                quoted(&res),
                quoted(&kebab(&f.name)),
                descs_of(f),
                ret_of(f),
                tuple(&ps)
            );
        }
        for f in &k.statics {
            let ps = names_of(f);
            let _ = writeln!(
                s,
                "    @staticmethod\n    def {}({}):\n        return _c.static({}, {}, [{}], {}, {})\n",
                f.name,
                ps.join(", "),
                quoted(&res),
                quoted(&kebab(&f.name)),
                descs_of(f),
                ret_of(f),
                tuple(&ps)
            );
        }
        s.push_str(
            "    def close(self):\n        _c.drop(getattr(self, \"_aw\", None))\n        self._aw = None\n\n\
             \x20   def __enter__(self):\n        return self\n\n    def __exit__(self, *exc):\n        self.close()\n\n\
             \x20   def __del__(self):\n        try:\n            self.close()\n        except Exception:\n            pass\n",
        );
    }
    for f in functions {
        let params: Vec<String> = f.params.iter().map(|p| p.name.clone()).collect();
        let descs: Vec<String> = f.params.iter().map(|p| py_desc(&p.ty)).collect();
        let ret = f.result.as_ref().map_or("None".into(), py_desc);
        let doc = f.doc.as_deref().map_or(String::new(), |d| format!("\n\n{d}"));
        let _ = writeln!(
            s,
            "\ndef {name}({ps}):\n    {doc}\n    return _c.call({wit}, [{descs}], {ret}, {args})\n",
            name = f.name,
            ps = params.join(", "),
            doc = quoted(&format!("{}{doc}", f.python_signature())),
            wit = quoted(&kebab(&f.name)),
            descs = descs.join(", "),
            args = if params.is_empty() {
                "()".into()
            } else {
                format!("({},)", params.join(", "))
            },
        );
    }
    s
}

/// A C function the Wasm build can carry: numbers, `bool` and `const char *` strings in,
/// a number, `bool` or string out; no out-parameters, buffers or callbacks.
pub fn c_in_wasm(f: &Function) -> Option<String> {
    c_member(f, None, &f.name).err().or_else(|| not_in_wasm(f))
}

/// The Rust FFI type for a C type as wasm32 sees it (`long` and `size_t` are 32 bits there).
fn c_ffi_type(native: &str) -> Option<&'static str> {
    let t = native.replace('*', " * ");
    let words: Vec<&str> = t
        .split_whitespace()
        .filter(|w| *w != "const" && *w != "volatile")
        .collect();
    let has = |w: &str| words.contains(&w);
    if has("*") {
        return (has("char") && words.iter().filter(|w| **w == "*").count() == 1).then_some("*const c_char");
    }
    let unsigned = has("unsigned");
    Some(match words.as_slice() {
        ["bool"] | ["_Bool"] => "bool",
        ["float"] => "f32",
        ["double"] => "f64",
        ["int8_t"] => "i8",
        ["uint8_t"] => "u8",
        ["int16_t"] => "i16",
        ["uint16_t"] => "u16",
        ["int32_t"] => "i32",
        ["uint32_t"] => "u32",
        ["int64_t"] => "i64",
        ["uint64_t"] => "u64",
        ["size_t"] | ["uintptr_t"] => "usize",
        ["ssize_t"] | ["ptrdiff_t"] | ["intptr_t"] => "isize",
        _ if has("long") && words.iter().filter(|w| **w == "long").count() == 2 => {
            if unsigned {
                "c_ulonglong"
            } else {
                "c_longlong"
            }
        }
        _ if has("long") => {
            if unsigned {
                "c_ulong"
            } else {
                "c_long"
            }
        }
        _ if has("short") => {
            if unsigned {
                "c_ushort"
            } else {
                "c_short"
            }
        }
        _ if has("char") => {
            if unsigned {
                "c_uchar"
            } else {
                "c_char"
            }
        }
        _ if has("int") || has("unsigned") || has("signed") => {
            if unsigned {
                "c_uint"
            } else {
                "c_int"
            }
        }
        _ => return None,
    })
}

/// The Rust type the Wasm guest passes for `t` (its owned form).
fn guest_type(t: &Type) -> String {
    match t {
        Type::Bool => "bool".into(),
        Type::Int { bits, signed } => format!("{}{bits}", if *signed { "i" } else { "u" }),
        Type::Float { bits } => format!("f{bits}"),
        Type::String => "String".into(),
        _ => "()".into(),
    }
}

/// For a C file in the Wasm build: a Rust crate whose `pub fn`s call its functions (compiled for
/// Wasm into the static library `lib`), so the Rust guest builds it as it builds a Rust file.
/// Only the functions `c_in_wasm` accepts are in `module`.
pub fn c_wasm_user(module: &Module, lib: &str) -> String {
    c_wasm_user_with_classes(module, lib).0
}

/// One C function as Rust: its `extern` declaration and a wrapper with Rust types, or why not.
/// `receiver`: a method's handle (`self.h`), passed first; `rust_name`: the wrapper's name.
fn c_member(f: &Function, receiver: Option<&str>, rust_name: &str) -> Result<(String, String), String> {
    let number = |t: &Type| matches!(t, Type::Int { .. } | Type::Float { .. } | Type::Bool);
    let symbol = f.native_name.as_deref().unwrap_or(&f.name);
    let mut cparams: Vec<String> = Vec::new();
    let mut params: Vec<String> = Vec::new();
    let mut prep = String::new();
    let mut args: Vec<String> = Vec::new();
    if let Some(r) = receiver {
        cparams.push("h: *mut c_void".into());
        params.push(r.to_string());
        args.push("self.h".into());
    }
    for (i, p) in f.params.iter().enumerate() {
        if p.out || matches!(p.ty, Type::Callback { .. }) {
            return Err(format!(
                "parameter `{}` doesn't cross into Wasm from C yet",
                p.name
            ));
        }
        match (&p.ty, &p.length) {
            (Type::String, None) => {
                cparams.push(format!("a{i}: *const c_char"));
                params.push(format!("{}: String", p.name));
                let _ = writeln!(
                    prep,
                    "    let s{i} = CString::new({}).expect(\"a string with a NUL character can't pass to C\");",
                    p.name
                );
                args.push(format!("s{i}.as_ptr()"));
            }
            (Type::String, Some(l)) => {
                cparams.push(format!(
                    "a{i}: *const c_char, n{i}: {}",
                    c_ffi_type(&l.native).unwrap_or("usize")
                ));
                params.push(format!("{}: String", p.name));
                args.push(format!("{0}.as_ptr() as *const c_char, {0}.len() as _", p.name));
            }
            (Type::List { item, .. }, Some(l)) if number(item) => {
                let elem = guest_type(item);
                cparams.push(format!(
                    "a{i}: *const {elem}, n{i}: {}",
                    c_ffi_type(&l.native).unwrap_or("usize")
                ));
                params.push(format!("{}: Vec<{elem}>", p.name));
                args.push(format!("{0}.as_ptr(), {0}.len() as _", p.name));
            }
            (t, None) if number(t) && c_ffi_type(&p.native).is_some() => {
                cparams.push(format!("a{i}: {}", c_ffi_type(&p.native).expect("checked")));
                params.push(format!("{}: {}", p.name, guest_type(t)));
                args.push(format!("{} as _", p.name));
            }
            _ => {
                return Err(format!(
                    "parameter `{}` (`{}`) doesn't cross into Wasm from C yet (numbers, bool, strings and number lists do)",
                    p.name, p.native
                ));
            }
        }
    }
    let (cret, ret, body) = match (&f.result, &f.result_len) {
        (None, _) => (String::new(), String::new(), "CALL;".to_string()),
        (Some(Type::String), None) => {
            let free = if f.frees_result {
                "\n    unsafe { free(p as *mut c_void) };"
            } else {
                ""
            };
            (
                " -> *const c_char".to_string(),
                " -> String".to_string(),
                format!(
                    "let p = CALL;\n    if p.is_null() {{\n        return String::new();\n    }}\n    \
                     let s = unsafe {{ CStr::from_ptr(p) }}.to_string_lossy().into_owned();{free}\n    s"
                ),
            )
        }
        (Some(Type::List { item, .. }), Some(_)) if number(item) => {
            let elem = guest_type(item);
            cparams.push("out_len: *mut usize".into());
            args.push("&mut n".into());
            let free = if f.frees_result {
                "\n    unsafe { free(p as *mut c_void) };"
            } else {
                ""
            };
            (
                format!(" -> *const {elem}"),
                format!(" -> Vec<{elem}>"),
                format!(
                    "let mut n: usize = 0;\n    let p = CALL;\n    if p.is_null() {{\n        return Vec::new();\n    }}\n    \
                     let v = unsafe {{ std::slice::from_raw_parts(p, n) }}.to_vec();{free}\n    v"
                ),
            )
        }
        (Some(t), None) if number(t) => {
            let cty = f
                .native_result
                .as_deref()
                .and_then(c_ffi_type)
                .ok_or("its result doesn't cross into Wasm from C yet")?;
            (
                format!(" -> {cty}"),
                format!(" -> {}", guest_type(t)),
                if *t == Type::Bool {
                    "CALL".into()
                } else {
                    "CALL as _".into()
                },
            )
        }
        _ => {
            return Err(
                "its result doesn't cross into Wasm from C yet (numbers, bool, strings and number lists do)"
                    .into(),
            );
        }
    };
    // Renamed when compiled (`-D`), so they can't clash with the component's own exports.
    let decl = format!(
        "    #[link_name = \"antweft_c_{symbol}\"]\n    fn c_{symbol}({}){cret};\n",
        cparams.join(", ")
    );
    let call = format!("(unsafe {{ c_{symbol}({}) }})", args.join(", "));
    // A list result's length goes in last, after the other arguments.
    let body = body.replace("CALL", &call);
    let text = format!(
        "pub fn {rust_name}({}){ret} {{\n{prep}    {body}\n}}\n",
        params.join(", ")
    );
    Ok((decl, text))
}

/// [`c_wasm_user`], and the members of C++ classes left out (`(class.member, why)`). A C++ class
/// becomes a Rust struct holding the handle, with `new`, its methods and statics, and `Drop`
/// calling the free function, so the Wasm build carries it as a resource.
pub fn c_wasm_user_with_classes(module: &Module, lib: &str) -> (String, Vec<(String, String)>) {
    let mut decls = String::new();
    let mut fns = String::new();
    let mut left_out = Vec::new();
    for f in &module.functions {
        match c_member(f, None, &f.name) {
            Ok((d, t)) => {
                decls.push_str(&d);
                fns.push('\n');
                fns.push_str(&t);
            }
            Err(why) => left_out.push((f.name.clone(), why)),
        }
    }
    for c in &module.classes {
        let (Some(ctor), Some(free)) = (&c.constructor, &c.drop) else {
            continue;
        };
        let n = &c.name;
        let mut ctor_copy = ctor.clone();
        ctor_copy.result = None; // the handle, below
        let csym = ctor.native_name.as_deref().unwrap_or(&ctor.name);
        let Ok((cdecl, _)) = c_member(&ctor_copy, None, "new") else {
            left_out.push((
                n.clone(),
                "its constructor doesn't cross into Wasm from C++ yet".into(),
            ));
            continue;
        };
        // The constructor returns the handle.
        decls.push_str(&cdecl.replace(";\n", " -> *mut c_void;\n"));
        let _ = writeln!(
            decls,
            "    #[link_name = \"antweft_c_{free}\"]\n    fn c_{free}(h: *mut c_void);"
        );
        let (params, args): (Vec<String>, Vec<String>) = ctor
            .params
            .iter()
            .map(|p| match (&p.ty, &p.length) {
                (Type::String, Some(_)) => (
                    format!("{}: String", p.name),
                    format!("{0}.as_ptr() as *const c_char, {0}.len() as _", p.name),
                ),
                (Type::List { item, .. }, Some(_)) => (
                    format!("{}: Vec<{}>", p.name, guest_type(item)),
                    format!("{0}.as_ptr(), {0}.len() as _", p.name),
                ),
                (t, _) => (
                    format!("{}: {}", p.name, guest_type(t)),
                    format!("{} as _", p.name),
                ),
            })
            .unzip();
        let _ = write!(
            fns,
            "\n/// A C++ `{n}` (its handle).\npub struct {n} {{\n    h: *mut c_void,\n}}\n\n\
             impl Drop for {n} {{\n    fn drop(&mut self) {{\n        unsafe {{ c_{free}(self.h) }}\n    }}\n}}\n\n\
             impl {n} {{\n    pub fn new({}) -> Self {{\n        let h = unsafe {{ c_{csym}({}) }};\n        \
             if h.is_null() {{\n            panic!(\"{n}() failed\");\n        }}\n        {n} {{ h }}\n    }}\n",
            params.join(", "),
            args.join(", ")
        );
        for m in &c.methods {
            let receiver = match m.receiver {
                antweft_core::Receiver::Mut => "&mut self",
                _ => "&self",
            };
            match c_member(&m.function, Some(receiver), &m.function.name) {
                Ok((d, t)) => {
                    decls.push_str(&d);
                    for line in t.lines() {
                        let _ = writeln!(fns, "    {line}");
                    }
                }
                Err(why) => left_out.push((format!("{n}.{}", m.function.name), why)),
            }
        }
        for f in &c.statics {
            match c_member(f, None, &f.name) {
                Ok((d, t)) => {
                    decls.push_str(&d);
                    for line in t.lines() {
                        let _ = writeln!(fns, "    {line}");
                    }
                }
                Err(why) => left_out.push((format!("{n}.{}", f.name), why)),
            }
        }
        fns.push_str("}\n");
    }
    let text = format!(
        "//! Generated by Antweft: the C functions of {}, as Rust functions for the Wasm build.\n\
         #![allow(clippy::all, unused_imports, non_snake_case, unused_mut)]\n\
         use std::ffi::{{CStr, CString}};\nuse std::os::raw::*;\n\n\
         #[link(name = \"{lib}\", kind = \"static\")]\nunsafe extern \"C\" {{\n{decls}    fn free(p: *mut c_void);\n}}\n{fns}",
        module.path.display()
    );
    (text, left_out)
}

/// What a Go function in a Wasm build passes for `t` (as written in Go: `native`): the
/// `//go:wasmexport` parameter types and how the user's value is made from them.
fn go_wasm_param(t: &Type, native: &str, name: &str) -> Option<(String, String)> {
    let native = native.trim();
    match t {
        Type::String => Some((
            format!("{name}_p, {name}_n uint32"),
            format!("aw_str({name}_p, {name}_n)"),
        )),
        Type::Bool => Some((format!("{name} int32"), format!("{name} != 0"))),
        Type::Int { bits, signed } => {
            let w = if *bits <= 32 { "32" } else { "64" };
            let sign = if *signed { "int" } else { "uint" };
            Some((format!("{name} {sign}{w}"), format!("{native}({name})")))
        }
        Type::Float { bits } => Some((format!("{name} float{bits}"), format!("{native}({name})"))),
        _ => None,
    }
}

/// A Go file as a Wasm module (GOOS=wasip1, `//go:wasmexport`): the `main` package wrapping the
/// user's package `pkg` (imported from `import_path`), its Python module, and the functions left
/// out with why. Numbers, bool and strings cross; strings through the module's memory.
pub fn go_wasm(
    module: &Module,
    pkg: &str,
    import_path: &str,
    wasm_file: &str,
) -> (String, String, Vec<(String, String)>) {
    let mut go = format!(
        "// Generated by Antweft from {}: its functions as a WASI module for `antweft run --wasm`.\n\
         package main\n\nimport (\n\tuser {:?}\n\t\"unsafe\"\n)\n\nfunc main() {{}}\n\n\
         // Memory the host writes strings into, kept alive until it frees them.\n\
         var aw_kept = map[uint32][]byte{{}}\n\n\
         //go:wasmexport antweft_alloc\nfunc aw_alloc(n uint32) uint32 {{\n\tb := make([]byte, n+1)\n\tp := uint32(uintptr(unsafe.Pointer(&b[0])))\n\taw_kept[p] = b\n\treturn p\n}}\n\n\
         //go:wasmexport antweft_free\nfunc aw_free(p uint32) {{ delete(aw_kept, p) }}\n\n\
         func aw_str(p, n uint32) string {{\n\tif n == 0 {{\n\t\treturn \"\"\n\t}}\n\treturn string(unsafe.Slice((*byte)(unsafe.Pointer(uintptr(p))), n))\n}}\n\n\
         // A returned string: its bytes stay alive until the next call returns one.\n\
         var aw_last []byte\n\n\
         func aw_ret(s string) uint64 {{\n\taw_last = []byte(s)\n\tif len(aw_last) == 0 {{\n\t\treturn 0\n\t}}\n\treturn uint64(uintptr(unsafe.Pointer(&aw_last[0])))<<32 | uint64(len(aw_last))\n}}\n",
        module.path.display(),
        import_path
    );
    let _ = pkg;
    let mut py = format!(
        "\"\"\"Built by Antweft from {}, as a WASI module (`antweft run --wasm`).\"\"\"\n\n\
         from antweft import _wasm\n\n_c = _wasm.GoModule(__file__, {})\n",
        module.path.display(),
        quoted(wasm_file)
    );
    let mut left_out = Vec::new();
    for f in &module.functions {
        let params: Option<Vec<(String, String)>> = f
            .params
            .iter()
            .map(|p| go_wasm_param(&p.ty, &p.native, &format!("a_{}", p.name)))
            .collect();
        let result_ok = match &f.result {
            None => true,
            Some(Type::String | Type::Bool | Type::Int { .. } | Type::Float { .. }) => f
                .native_result
                .as_deref()
                .is_some_and(|r| !r.contains(',') && !r.contains("error")),
            _ => false,
        };
        let Some(params) = params.filter(|_| result_ok && !f.c_export) else {
            left_out.push((
                f.name.clone(),
                "doesn't cross into Wasm from Go yet (numbers, bool and strings do)".into(),
            ));
            continue;
        };
        let decl: Vec<String> = params.iter().map(|(d, _)| d.clone()).collect();
        let args: Vec<String> = params.iter().map(|(_, a)| a.clone()).collect();
        let call = format!("user.{}({})", f.name, args.join(", "));
        let (ret, body) = match &f.result {
            None => (String::new(), format!("\t{call}\n")),
            Some(Type::String) => (" uint64".into(), format!("\treturn aw_ret({call})\n")),
            Some(Type::Bool) => (
                " int32".into(),
                format!("\tif {call} {{\n\t\treturn 1\n\t}}\n\treturn 0\n"),
            ),
            Some(Type::Int { bits, signed }) => {
                let w = if *bits <= 32 { "32" } else { "64" };
                let t = format!("{}{w}", if *signed { "int" } else { "uint" });
                (format!(" {t}"), format!("\treturn {t}({call})\n"))
            }
            Some(Type::Float { bits }) => {
                (format!(" float{bits}"), format!("\treturn float{bits}({call})\n"))
            }
            Some(_) => unreachable!("checked"),
        };
        let _ = write!(
            go,
            "\n//go:wasmexport {}\nfunc aw_{}({}){ret} {{\n{body}}}\n",
            f.name,
            f.name,
            decl.join(", ")
        );
        let kind = |t: &Type| match t {
            Type::String => "'str'",
            Type::Bool => "'bool'",
            Type::Float { .. } => "'float'",
            _ => "'int'",
        };
        let pnames: Vec<String> = f.params.iter().map(|p| p.name.clone()).collect();
        let kinds: Vec<&str> = f.params.iter().map(|p| kind(&p.ty)).collect();
        let doc = f.doc.as_deref().map_or(String::new(), |d| format!("\n\n{d}"));
        let _ = write!(
            py,
            "\n\ndef {name}({ps}):\n    {doc}\n    return _c.call({name_q}, [{kinds}], {ret}, ({args}))\n",
            name = f.name,
            ps = pnames.join(", "),
            doc = quoted(&format!("{}{doc}", f.python_signature())),
            name_q = quoted(&f.name),
            kinds = kinds.join(", "),
            ret = f.result.as_ref().map_or("None", kind),
            args = if pnames.is_empty() {
                String::new()
            } else {
                format!("{},", pnames.join(", "))
            },
        );
    }
    (go, py, left_out)
}
