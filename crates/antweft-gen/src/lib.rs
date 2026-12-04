//! Writes the glue code from the type core.
//!
//! - **Rust:** a hidden workspace where the user's file is the root of its own crate and a
//!   second crate holds the C-ABI shims, built as a static library.
//! - **Python:** one C extension module per source file, calling the shims directly and
//!   following the GIL policy.
//!
//! Everything here is pure: it turns a [`Module`] into file contents. Writing the files and
//! running the compilers is `antweft-build`'s job.

mod exports;
mod go;
mod pyext;
mod rust;
mod stubs;
mod wasm;
pub use wasm::{
    WIT_BINDGEN, c_in_wasm, c_wasm_user, c_wasm_user_with_classes, go_wasm, not_in_wasm, wasm_functions,
    wasm_guest, wasm_guest_on, wasm_python, wit_world,
};

pub use exports::exports_library;
pub use go::{GO_MODULE, go_import_path, go_library_name, go_mod, go_mod_with, go_wrappers, import_of};
pub use pyext::python_extension;
pub use pyext::python_extension_with;
pub use rust::{
    MARKER, cargo_config, dependency_line, remap_arg, shim_crate, shim_crate_on, user_crate_manifest,
    workspace_manifest,
};
pub use stubs::{STUB_HEADER, stub};

use antweft_core::{Function, Type};

/// The Rust edition the user's file is compiled with: the one `cargo new` uses.
pub const RUST_EDITION: &str = "2024";

/// The oldest Rust that can build it (edition 2024 arrived in Rust 1.85).
pub const MIN_RUST: (u32, u32) = (1, 85);

/// Names used for one module's generated crates and symbols.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Names {
    /// The Python module, e.g. `fast`.
    pub module: String,
    /// The crate built from the user's file. It's the module name when Cargo accepts it, so
    /// cargo's own messages say "`fast` (lib)".
    pub user_crate: String,
    /// The crate holding the C-ABI shims.
    pub shim_crate: String,
}

impl Names {
    /// `None` when the module name isn't plain ASCII, which C symbol names need for now.
    pub fn new(module: &str) -> Option<Names> {
        if !module.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return None;
        }
        let user_crate = if RESERVED_CRATE_NAMES.contains(&module) {
            format!("user_{module}")
        } else {
            module.to_string()
        };
        Some(Names {
            module: module.to_string(),
            user_crate,
            shim_crate: format!("antweft_shim_{module}"),
        })
    }

    /// The C symbol of a function's shim, e.g. `antweft_fast__add`.
    pub fn symbol(&self, function: &str) -> String {
        format!("antweft_{}__{function}", self.module)
    }

    /// The C symbol that frees strings and bytes this module's Rust code returned.
    ///
    /// Helpers use one underscore after the module name and shims two, so no function name can
    /// produce a helper's symbol (`pub fn free` used to clash with `antweft_fast__free`).
    pub fn free_symbol(&self) -> String {
        format!("antweft_{}_free", self.module)
    }

    /// The C symbol of a class's constructor, method or static function: `antweft_fast__Counter__add`.
    pub fn method_symbol(&self, class: &str, function: &str) -> String {
        format!("antweft_{}__{class}__{function}", self.module)
    }

    /// The C symbol that drops one object of `class`.
    pub fn drop_symbol(&self, class: &str) -> String {
        format!("antweft_{}_drop_{class}", self.module)
    }

    /// The C symbol that frees an array this module's Rust code returned.
    pub fn array_free_symbol(&self) -> String {
        format!("antweft_{}_free_array", self.module)
    }

    /// The C symbol that frees a list or option of type `t` this module's Rust code returned.
    pub fn list_free_symbol(&self, t: &Type) -> String {
        format!("antweft_{}_free_{}", self.module, mangle(t))
    }
}

/// A list type's name in generated symbols: `list_list_str` is `list[list[str]]`.
pub(crate) fn mangle(t: &Type) -> String {
    match t {
        Type::Bool => "bool".into(),
        Type::Int { signed, bits } => format!("{}{bits}", if *signed { "i" } else { "u" }),
        Type::Float { bits } => format!("f{bits}"),
        Type::String => "str".into(),
        Type::Bytes => "bytes".into(),
        Type::List { item, .. } => format!("list_{}", mangle(item)),
        Type::Option { some } => format!("opt_{}", mangle(some)),
        Type::Enum(e) => format!("enum_{}", e.name),
        Type::Record(r) => format!("rec_{}", r.name),
        Type::Map { key, value } => format!("map_{}_{}", mangle(key), mangle(value)),
        Type::Set { item } => format!("set_{}", mangle(item)),
        other => unreachable!("not a compound item built in this version: {other:?}"),
    }
}

/// Every distinct list, option and enum type inside `t` (inner ones first), for generating
/// converters and free functions once each.
pub(crate) fn compound_types(t: &Type, out: &mut Vec<Type>) {
    let t = match t {
        Type::Result { ok: Some(ok), .. } => return compound_types(ok, out),
        Type::List { item, .. } => {
            compound_types(item, out);
            // `borrowed` doesn't change the boundary form.
            Type::List {
                item: item.clone(),
                borrowed: false,
            }
        }
        // An optional object crosses as a nullable handle: no boundary struct.
        Type::Option { some } if matches!(**some, Type::Object { .. }) => return,
        Type::Option { some } => {
            compound_types(some, out);
            t.clone()
        }
        Type::Enum(_) => t.clone(),
        // A map crosses as a list of keys and a list of values; a set as a list.
        Type::Map { key, value } => {
            for part in [key, value] {
                compound_types(
                    &Type::List {
                        item: part.clone(),
                        borrowed: false,
                    },
                    out,
                );
            }
            t.clone()
        }
        Type::Set { item } => {
            compound_types(
                &Type::List {
                    item: item.clone(),
                    borrowed: false,
                },
                out,
            );
            t.clone()
        }
        Type::Record(r) => {
            for f in &r.fields {
                compound_types(&f.ty, out);
            }
            t.clone()
        }
        _ => return,
    };
    if !out.contains(&t) {
        out.push(t);
    }
}

/// Does a returned `t` hold memory Rust allocated, which Rust must free (whoever allocates frees)?
pub(crate) fn needs_free(t: &Type) -> bool {
    match t {
        Type::String | Type::Bytes | Type::List { .. } | Type::Map { .. } | Type::Set { .. } => true,
        Type::Option { some } => needs_free(some),
        Type::Record(r) => r.fields.iter().any(field_needs_free),
        _ => false,
    }
}

/// Does a returned record's field hold memory to free? A fixed-size array is inline in the record.
pub(crate) fn field_needs_free(f: &antweft_core::Field) -> bool {
    f.len.is_none() && f.shape.is_empty() && needs_free(&f.ty)
}

/// Names Cargo refuses for a package (Rust keywords) or that would shadow a standard crate.
const RESERVED_CRATE_NAMES: &[&str] = &[
    "abstract",
    "alloc",
    "as",
    "async",
    "await",
    "become",
    "box",
    "break",
    "const",
    "continue",
    "core",
    "crate",
    "do",
    "dyn",
    "else",
    "enum",
    "extern",
    "false",
    "final",
    "fn",
    "for",
    "gen",
    "if",
    "impl",
    "in",
    "let",
    "loop",
    "macro",
    "match",
    "mod",
    "move",
    "mut",
    "override",
    "priv",
    "proc_macro",
    "pub",
    "ref",
    "return",
    "self",
    "static",
    "std",
    "struct",
    "super",
    "test",
    "trait",
    "true",
    "try",
    "type",
    "typeof",
    "unsafe",
    "unsized",
    "use",
    "virtual",
    "where",
    "while",
    "yield",
];

/// Why a function can't be built yet even though `check` accepts it, if so.
pub fn not_built_yet(f: &Function) -> Option<String> {
    if !f.name.is_ascii() {
        return Some("its name isn't plain ASCII, which C symbols can't carry yet".into());
    }
    f.params
        .iter()
        .map(|p| &p.ty)
        .chain(f.result.as_ref())
        .find_map(record_problem)
}

/// Why a record inside `t` can't become a Python dataclass, if one can't. Every other type
/// the scanners accept is built.
fn record_problem(t: &Type) -> Option<String> {
    match t {
        Type::Result { ok, err } => ok
            .as_deref()
            .and_then(record_problem)
            .or_else(|| record_problem(err)),
        Type::List { item: inner, .. } | Type::Option { some: inner } | Type::Set { item: inner } => {
            record_problem(inner)
        }
        Type::Map { key, value } => record_problem(key).or_else(|| record_problem(value)),
        Type::Record(r) => {
            if r.fields.is_empty() {
                // C and Rust disagree on its size (1 byte vs 0), and Python needs no class for it.
                return Some(format!("its record `{}` has no fields", r.name));
            }
            if let Some(f) = r
                .fields
                .iter()
                .find(|f| PYTHON_KEYWORDS.contains(&f.name.as_str()))
            {
                return Some(format!(
                    "its record `{}` has a field named `{}`, a Python keyword, which a dataclass can't declare",
                    r.name, f.name
                ));
            }
            r.fields.iter().find_map(|f| record_problem(&f.ty))
        }
        _ => None,
    }
}

/// Words Python reserves: a dataclass field can't be named after one.
pub(crate) const PYTHON_KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue", "def",
    "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import", "in", "is",
    "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while", "with", "yield",
];

/// Everything callable that this version builds: functions, and every class's constructor,
/// static functions and methods. For collecting the types a module needs.
pub fn callables(module: &antweft_core::Module) -> Vec<&Function> {
    let mut out = buildable(&module.functions);
    for c in &module.classes {
        out.extend(
            c.constructor
                .iter()
                .chain(&c.statics)
                .chain(c.methods.iter().map(|m| &m.function)),
        );
    }
    out.retain(|f| not_built_yet(f).is_none());
    out
}

/// The functions of a module that this version builds.
pub fn buildable(functions: &[Function]) -> Vec<&Function> {
    functions.iter().filter(|f| not_built_yet(f).is_none()).collect()
}

/// A Rust string literal that is also a valid TOML basic string (both accept JSON escapes).
pub(crate) fn quoted(s: &str) -> String {
    serde_json::to_string(s).expect("strings serialize")
}

#[cfg(test)]
mod tests {
    use super::*;
    use antweft_core::Param;

    fn f(name: &str, params: Vec<(&str, Type, &str)>, result: Option<(Type, &str)>) -> Function {
        let params = params
            .into_iter()
            .map(|(n, ty, native)| Param {
                name: n.into(),
                ty,
                native: native.into(),
                length: None,
                callback: Default::default(),
                out: false,
                dims: Vec::new(),
                shape: None,
            })
            .collect();
        let (result, native) = match result {
            Some((t, n)) => (Some(t), Some(n.to_string())),
            None => (None, None),
        };
        Function::new(name.into(), params, result, native, 1)
    }

    #[test]
    fn names_follow_the_module_and_avoid_keywords() {
        let n = Names::new("fast").unwrap();
        assert_eq!(n.user_crate, "fast");
        assert_eq!(n.shim_crate, "antweft_shim_fast");
        assert_eq!(n.symbol("add"), "antweft_fast__add");
        assert_eq!(Names::new("type").unwrap().user_crate, "user_type");
        assert_eq!(Names::new("core").unwrap().user_crate, "user_core");
        assert!(Names::new("résumé").is_none());
    }

    #[test]
    fn every_m1_type_is_built() {
        let i64t = Type::Int {
            signed: true,
            bits: 64,
        };
        assert!(
            not_built_yet(&f(
                "add",
                vec![("a", i64t.clone(), "i64")],
                Some((i64t.clone(), "i64"))
            ))
            .is_none()
        );
        assert!(not_built_yet(&f("n", vec![("s", Type::String, "&str")], None)).is_none());
        assert!(not_built_yet(&f("g", vec![], Some((Type::String, "String")))).is_none());
        assert!(not_built_yet(&f("größe", vec![], None)).is_some());
        // Everything the scanners accept is built;
        // and no generator ever receives them early.
        let list = Type::List {
            item: Box::new(i64t.clone()),
            borrowed: false,
        };
        let nested = Type::List {
            item: Box::new(list.clone()),
            borrowed: false,
        };
        let opt = Type::Option {
            some: Box::new(i64t.clone()),
        };
        assert!(not_built_yet(&f("a", vec![("v", nested.clone(), "Vec<Vec<i64>>")], None)).is_none());
        assert!(not_built_yet(&f("b", vec![], Some((opt.clone(), "Option<i64>")))).is_none());
        let of_opts = Type::List {
            item: Box::new(opt),
            borrowed: false,
        };
        assert!(not_built_yet(&f("c", vec![("v", of_opts, "Vec<Option<i64>>")], None)).is_none());
        let point = Type::Record(antweft_core::Record {
            name: "Point".into(),
            fields: vec![],
            line: 1,
            union: false,
        });
        let opt_rec = Type::Option {
            some: Box::new(Type::List {
                item: Box::new(point),
                borrowed: false,
            }),
        };
        let why = not_built_yet(&f("e", vec![("p", opt_rec, "Option<Vec<Point>>")], None));
        assert_eq!(
            why.as_deref(),
            Some("its record `Point` has no fields"),
            "a record that can't be a dataclass is caught even nested in an option and a list"
        );
        let res = Type::Result {
            ok: Some(Box::new(nested)),
            err: Box::new(Type::String),
        };
        assert!(not_built_yet(&f("d", vec![], Some((res, "Result<Vec<Vec<i64>>, E>")))).is_none());
        let _ = list;
    }

    #[test]
    fn quoting_is_toml_safe() {
        assert_eq!(quoted(r"C:\Users\me\fast.rs"), r#""C:\\Users\\me\\fast.rs""#);
        assert_eq!(quoted("a\"b"), r#""a\"b""#);
    }
}
