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
            Type::Record(r) => r.fields.iter().all(|f| carried(&f.ty)),
            Type::Enum(_) => true,
            // A callback crosses as a slot number; the component calls the host back.
            Type::Callback { params, result } => {
                params.iter().all(|(t, _)| callback_value(t)) && result.as_deref().is_none_or(callback_value)
            }
            Type::Object { .. } | Type::Map { .. } | Type::Set { .. } => false,
        }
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
        Type::Record(_) | Type::Enum(_) | Type::Result { .. } => true,
        Type::List { item, .. } => needs_conversion(item),
        Type::Option { some } => needs_conversion(some),
        _ => false,
    }
}

/// The guest crate around the user's crate: `(Cargo.toml, src/lib.rs)`. `user_dir` is the
/// user crate's folder, relative to the guest's.
pub fn wasm_guest(names: &Names, module: &Module, user_dir: &str) -> (String, String) {
    let manifest = format!(
        "# Generated by Antweft. Don't edit: it's rewritten on every build.\n\
         [package]\nname = {}\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n\
         [lib]\npath = \"lib.rs\"\ncrate-type = [\"cdylib\"]\n\n\
         [dependencies]\nwit-bindgen = \"{WIT_BINDGEN}\"\nuser = {{ package = {}, path = {} }}\n",
        quoted(&format!("antweft-wasm-{}", names.module)),
        quoted(&names.user_crate),
        quoted(&format!("../{user_dir}")),
    );
    let functions = wasm_functions(module);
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
                        format!(
                            "{}: {}",
                            f.name,
                            to_user(&format!("v.{}", snake(&kebab(&f.name))), &f.ty)
                        )
                    })
                    .collect();
                let from: Vec<String> = r
                    .fields
                    .iter()
                    .map(|f| {
                        format!(
                            "{}: {}",
                            snake(&kebab(&f.name)),
                            from_user(&format!("v.{}", f.name), &f.ty)
                        )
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
        other => unreachable!("not carried into Wasm: {other:?}"),
    }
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
                let _ = writeln!(s, "\n@_dc.dataclass(frozen=True)\nclass {}:", r.name);
                for f in &r.fields {
                    let _ = writeln!(s, "    {}: {}", f.name, f.ty.python());
                }
                let fields: Vec<String> = r
                    .fields
                    .iter()
                    .map(|f| {
                        format!(
                            "({}, {}, {})",
                            quoted(&f.name),
                            quoted(&kebab(&f.name)),
                            py_desc(&f.ty)
                        )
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
    let plain = |t: &Type| {
        matches!(
            t,
            Type::Bool | Type::Int { .. } | Type::Float { .. } | Type::String
        )
    };
    if let Some(p) = f
        .params
        .iter()
        .find(|p| p.out || p.length.is_some() || !plain(&p.ty) || c_ffi_type(&p.native).is_none())
    {
        return Some(format!(
            "parameter `{}` (`{}`) doesn't cross into Wasm from C yet (numbers, bool and strings do)",
            p.name, p.native
        ));
    }
    if f.result_len.is_some() || f.result.as_ref().is_some_and(|t| !plain(t)) {
        return Some("its result doesn't cross into Wasm from C yet (numbers, bool and strings do)".into());
    }
    if let Some(n) = &f.native_result
        && f.result.is_some()
        && c_ffi_type(n).is_none()
    {
        return Some(format!("its result `{n}` doesn't cross into Wasm from C yet"));
    }
    not_in_wasm(f)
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
    let mut decls = String::new();
    let mut fns = String::new();
    for f in &module.functions {
        let symbol = f.native_name.as_deref().unwrap_or(&f.name);
        let cparams: Vec<String> = f
            .params
            .iter()
            .enumerate()
            .map(|(i, p)| format!("a{i}: {}", c_ffi_type(&p.native).unwrap_or("i32")))
            .collect();
        let cret = match (&f.result, &f.native_result) {
            (Some(_), Some(n)) => format!(" -> {}", c_ffi_type(n).unwrap_or("i32")),
            _ => String::new(),
        };
        // Renamed when compiled (`-D`), so they can't clash with the component's own exports.
        let _ = writeln!(
            decls,
            "    #[link_name = \"antweft_c_{symbol}\"]\n    fn c_{}({}){cret};",
            f.name,
            cparams.join(", ")
        );
        let params: Vec<String> = f
            .params
            .iter()
            .map(|p| format!("{}: {}", p.name, guest_type(&p.ty)))
            .collect();
        let mut prep = String::new();
        let args: Vec<String> = f
            .params
            .iter()
            .enumerate()
            .map(|(i, p)| {
                if p.ty == Type::String {
                    let _ = writeln!(
                        prep,
                        "    let s{i} = CString::new({}).expect(\"a string with a NUL character can't pass to C\");",
                        p.name
                    );
                    format!("s{i}.as_ptr()")
                } else {
                    format!("{} as _", p.name)
                }
            })
            .collect();
        let call = format!("(unsafe {{ c_{}({}) }})", f.name, args.join(", "));
        let ret = f
            .result
            .as_ref()
            .map_or(String::new(), |t| format!(" -> {}", guest_type(t)));
        let body = match &f.result {
            None => format!("{call};"),
            Some(Type::String) => {
                let free = if f.frees_result {
                    "\n        unsafe { free(p as *mut c_void) };"
                } else {
                    ""
                };
                format!(
                    "let p = {call};\n    if p.is_null() {{\n        return String::new();\n    }}\n    \
                     let s = unsafe {{ CStr::from_ptr(p) }}.to_string_lossy().into_owned();{free}\n    s"
                )
            }
            Some(Type::Bool) => call,
            Some(_) => format!("{call} as _"),
        };
        let _ = writeln!(
            fns,
            "\npub fn {}({}){ret} {{\n{prep}    {body}\n}}",
            f.name,
            params.join(", ")
        );
    }
    format!(
        "//! Generated by Antweft: the C functions of {}, as Rust functions for the Wasm build.\n\
         #![allow(clippy::all, unused_imports, non_snake_case)]\n\
         use std::ffi::{{CStr, CString}};\nuse std::os::raw::*;\n\n\
         #[link(name = \"{lib}\", kind = \"static\")]\nunsafe extern \"C\" {{\n{decls}    fn free(p: *mut c_void);\n}}\n{fns}",
        module.path.display()
    )
}
