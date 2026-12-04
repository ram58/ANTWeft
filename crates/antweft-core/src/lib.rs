//! The type core: the one description of every exported function that all of Antweft shares.
//!
//! Scanners fill it, generators read it, and the build layer carries it. It is modelled on WIT
//! (the WebAssembly interface language), so the same description can later produce Wasm
//! components. See "The type core".

pub mod config;
pub mod exports;
pub mod project;

use serde::Serialize;
use std::path::PathBuf;

/// The version of the type model. Bumped whenever its meaning changes, so cached builds from an
/// older model are never reused.
pub const TYPE_MODEL_VERSION: u32 = 6;

/// Rule 7: calls taking strings or bytes release the GIL from this many bytes up.
/// The largest threshold measured on any machine (the macOS CI runner).
pub const GIL_RELEASE_BYTES: usize = 16 * 1024;

/// The language a module is written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    Rust,
    C,
    Go,
}

/// A type that can cross between languages (type table). Anything else is
/// skipped with a reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Type {
    Bool,
    Int {
        signed: bool,
        bits: u8,
    },
    Float {
        bits: u8,
    },
    /// UTF-8 text.
    String,
    /// Raw bytes.
    Bytes,
    /// Success with an optional value, or an error carried as a message.
    Result {
        ok: Option<Box<Type>>,
        err: Box<Type>,
    },
    /// A list. `borrowed`: a Rust `&[T]` or a C `const T *` with a length, which numeric items
    /// can pass without copying; otherwise an owned `Vec<T>`.
    List {
        item: Box<Type>,
        borrowed: bool,
    },
    /// A value or nothing: `T | None` in Python.
    Option {
        some: Box<Type>,
    },
    /// A struct crossing by copy; a frozen dataclass in Python.
    Record(Record),
    /// A fieldless enum; an `enum.IntEnum` in Python.
    Enum(Enum),
    /// A map: `dict[K, V]` in Python. Crosses as two parallel lists.
    Map {
        key: Box<Type>,
        value: Box<Type>,
    },
    /// A set: `set[T]` in Python. Crosses as a list.
    Set {
        item: Box<Type>,
    },
    /// A Python callable that native code calls back, for the call only. `params` are what it
    /// receives, with their native spelling (closures need it for `&str` and the like).
    Callback {
        params: Vec<(Type, String)>,
        result: Option<Box<Type>>,
    },
    /// A native object, kept on the native side and passed by handle; a class in Python.
    /// `mutable`: a `&mut` parameter (only one such use per call).
    Object {
        name: String,
        mutable: bool,
    },
    /// An N-dimensional array of numbers, C-contiguous: a NumPy array in Python. A parameter
    /// borrows the caller's memory without copying (`mutable`: native code writes into it); a
    /// result hands its memory to the NumPy array. `ndim`: the number of dimensions, `None` for
    /// any (Rust `ArrayViewD`). Its parameters' sizes are in [`Param::dims`] and
    /// [`Function::result_dims`].
    Array {
        item: Box<Type>,
        ndim: Option<u8>,
        mutable: bool,
    },
}

/// The most dimensions an array may have.
pub const MAX_DIMS: usize = 8;

/// One dimension of an array, as the source names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Dim {
    /// Whatever the array has (Rust `ndarray` types carry their own shape).
    Any,
    /// A fixed size: `img[h][w][3]`.
    Fixed(u64),
    /// The function's integer parameter of this name: filled from the array (and hidden from
    /// Python), or for a result, the value passed or a `size_t *` the function fills.
    Param(String),
}

impl Dim {
    pub fn shown(&self) -> String {
        match self {
            Dim::Any => "...".into(),
            Dim::Fixed(n) => n.to_string(),
            Dim::Param(p) => p.clone(),
        }
    }
}

/// One array a function names in `antweft: array`: `mut out[h][w]`, or `return[n]`.
#[derive(Debug, Clone, PartialEq)]
pub struct ArraySpec {
    pub name: String,
    pub mutable: bool,
    pub dims: Vec<Dim>,
}

/// Parses `img[h][w][3], mut out[h][w], return[n]`: the text after `antweft: array` in a C, C++
/// or Go comment.
pub fn parse_array_specs(text: &str) -> Result<Vec<ArraySpec>, String> {
    let mut out = Vec::new();
    for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (mutable, rest) = match part.strip_prefix("mut ") {
            Some(r) => (true, r.trim_start()),
            None => (false, part),
        };
        let open = rest
            .find('[')
            .ok_or_else(|| format!("`{part}` needs its sizes, e.g. `{rest}[n]`"))?;
        let name = rest[..open].trim().to_string();
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!("`{part}`: expected a parameter name before `[`"));
        }
        let mut dims = Vec::new();
        let mut r = &rest[open..];
        while let Some(t) = r.strip_prefix('[') {
            let close = t
                .find(']')
                .ok_or_else(|| format!("`{part}`: a `[` without its `]`"))?;
            let d = t[..close].trim();
            dims.push(match d.parse::<u64>() {
                Ok(n) => Dim::Fixed(n),
                Err(_) if !d.is_empty() && d.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') => {
                    Dim::Param(d.to_string())
                }
                Err(_) => {
                    return Err(format!(
                        "`{part}`: a size is a parameter name or a number, not `{d}`"
                    ));
                }
            });
            r = t[close + 1..].trim_start();
        }
        if !r.is_empty() {
            return Err(format!("`{part}`: unexpected `{r}` after the sizes"));
        }
        if dims.len() > MAX_DIMS {
            return Err(format!("`{part}`: at most {} dimensions cross", MAX_DIMS));
        }
        out.push(ArraySpec { name, mutable, dims });
    }
    Ok(out)
}

/// A parameter Python doesn't pass because its value comes from an array's shape: `array` is
/// the array parameter's name, or `return` for a `size_t *` the function fills with its
/// result's size along `axis`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ShapeOf {
    pub array: String,
    pub axis: usize,
}

/// A record (struct) definition, carried inside every type that uses it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Record {
    pub name: String,
    pub fields: Vec<Field>,
    /// 1-based line of the definition in the user's file.
    pub line: usize,
    /// A C `union`: its fields share one storage. In Python each field is
    /// `T | None`; coming from C all are set, going in exactly one is.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub union: bool,
}

/// One field of a record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Field {
    pub name: String,
    pub ty: Type,
    /// As written in the source language, e.g. `Vec<f64>` or `double`.
    pub native: String,
    /// A fixed-size array field `T x[N]` (C, Rust `[T; N]`, Go `[N]T`): `ty` is the list of
    /// `T`, always exactly `N` items, stored inline in the struct.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub len: Option<usize>,
    /// A fixed-size array of two or more dimensions, `T x[4][4]`: `ty` is the array of `T`
    /// (a NumPy array of exactly this shape), stored inline in the struct.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shape: Vec<usize>,
}

/// A fieldless enum definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Enum {
    pub name: String,
    pub variants: Vec<Variant>,
    /// 1-based line of the definition in the user's file.
    pub line: usize,
}

/// One enum variant and its integer value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Variant {
    pub name: String,
    pub value: i64,
}

/// `PointXY` -> `point-xy`, `HTTPCode` -> `http-code`: WIT names are kebab-case.
pub fn kebab(name: &str) -> String {
    let chars: Vec<char> = name.chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if c == '_' {
            out.push('-');
            continue;
        }
        if c.is_uppercase() && i > 0 {
            let prev = chars[i - 1];
            let next_lower = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
            if prev != '_' && (prev.is_lowercase() || prev.is_ascii_digit() || next_lower) {
                out.push('-');
            }
        }
        out.extend(c.to_lowercase());
    }
    out
}

impl Type {
    /// How the type looks from Python.
    /// A number's NumPy dtype name: `float32`, `uint8`, `bool`.
    pub fn numpy_dtype(&self) -> String {
        match self {
            Type::Bool => "bool".into(),
            Type::Int { signed, bits } => format!("{}int{bits}", if *signed { "" } else { "u" }),
            Type::Float { bits } => format!("float{bits}"),
            t => t.python(),
        }
    }

    pub fn python(&self) -> String {
        match self {
            Type::Bool => "bool".into(),
            Type::Int { .. } => "int".into(),
            Type::Float { .. } => "float".into(),
            Type::String => "str".into(),
            Type::Bytes => "bytes".into(),
            Type::Result { ok, .. } => ok.as_ref().map_or("None".into(), |t| t.python()),
            Type::List { item, .. } => format!("list[{}]", item.python()),
            Type::Option { some } => format!("{} | None", some.python()),
            Type::Record(r) => r.name.clone(),
            Type::Enum(e) => e.name.clone(),
            Type::Object { name, .. } => name.clone(),
            Type::Array { item, .. } => format!("NDArray[{}]", item.numpy_dtype()),
            Type::Map { key, value } => format!("dict[{}, {}]", key.python(), value.python()),
            Type::Set { item } => format!("set[{}]", item.python()),
            Type::Callback { params, result } => format!(
                "Callable[[{}], {}]",
                params
                    .iter()
                    .map(|(t, _)| t.python())
                    .collect::<Vec<_>>()
                    .join(", "),
                result.as_ref().map_or("None".into(), |r| r.python())
            ),
        }
    }

    /// The same type in WIT, the WebAssembly interface language the type core is modelled on.
    pub fn wit(&self) -> String {
        match self {
            Type::Bool => "bool".into(),
            Type::Int { signed, bits } => format!("{}{bits}", if *signed { "s" } else { "u" }),
            Type::Float { bits } => format!("f{bits}"),
            Type::String => "string".into(),
            Type::Bytes => "list<u8>".into(),
            Type::Result { ok, err } => match ok {
                Some(t) => format!("result<{}, {}>", t.wit(), err.wit()),
                None => format!("result<_, {}>", err.wit()),
            },
            Type::List { item, .. } => format!("list<{}>", item.wit()),
            Type::Option { some } => format!("option<{}>", some.wit()),
            Type::Record(r) => kebab(&r.name),
            Type::Enum(e) => kebab(&e.name),
            // A WIT resource: borrowed for the call, or owned when returned.
            Type::Object { name, .. } => kebab(name),
            Type::Map { key, value } => format!("list<tuple<{}, {}>>", key.wit(), value.wit()),
            // Not carried into Wasm; shown as its flat list.
            Type::Array { item, .. } => format!("list<{}>", item.wit()),
            Type::Set { item } => format!("list<{}>", item.wit()),
            // Not in WIT 0.2; a component would import it as a function.
            Type::Callback { params, result } => format!(
                "func({}){}",
                params.iter().map(|(t, _)| t.wit()).collect::<Vec<_>>().join(", "),
                result
                    .as_ref()
                    .map_or(String::new(), |r| format!(" -> {}", r.wit()))
            ),
        }
    }

    /// Data whose size, and so whose cost, depends on the call: strings, bytes, lists, and
    /// options or records holding them.
    pub fn is_sized_data(&self) -> bool {
        match self {
            Type::String
            | Type::Bytes
            | Type::List { .. }
            | Type::Map { .. }
            | Type::Set { .. }
            | Type::Array { .. } => true,
            Type::Option { some } => some.is_sized_data(),
            Type::Record(r) => r.fields.iter().any(|f| f.ty.is_sized_data()),
            _ => false,
        }
    }

    /// New in M2: lists, options, records and enums, anywhere inside this type.
    pub fn uses_m2_types(&self) -> bool {
        match self {
            Type::List { .. } | Type::Option { .. } | Type::Record(_) | Type::Enum(_) => true,
            Type::Result { ok, err } => ok.as_ref().is_some_and(|t| t.uses_m2_types()) || err.uses_m2_types(),
            _ => false,
        }
    }

    /// Every record and enum this type uses, nested ones first, each once.
    pub fn definitions<'a>(&'a self, out: &mut Vec<Definition<'a>>) {
        match self {
            Type::Result { ok, err } => {
                if let Some(t) = ok {
                    t.definitions(out);
                }
                err.definitions(out);
            }
            Type::List { item, .. } | Type::Set { item } => item.definitions(out),
            Type::Map { key, value } => {
                key.definitions(out);
                value.definitions(out);
            }
            Type::Option { some } => some.definitions(out),
            Type::Record(r) => {
                for f in &r.fields {
                    f.ty.definitions(out);
                }
                if !out
                    .iter()
                    .any(|d| matches!(d, Definition::Record(x) if x.name == r.name))
                {
                    out.push(Definition::Record(r));
                }
            }
            Type::Enum(e)
                if !out
                    .iter()
                    .any(|d| matches!(d, Definition::Enum(x) if x.name == e.name)) =>
            {
                out.push(Definition::Enum(e));
            }
            _ => {}
        }
    }

    /// bool, integers and floats: passed by value in a register, no memory to manage.
    pub fn is_scalar(&self) -> bool {
        matches!(self, Type::Bool | Type::Int { .. } | Type::Float { .. })
    }
}

/// A record or enum definition, as collected by [`Type::definitions`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Definition<'a> {
    Record(&'a Record),
    Enum(&'a Enum),
}

/// When a call releases Python's GIL (the GIL policy).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Gil {
    /// Numbers-only calls are faster than the cost of releasing (0.70x PyO3 when released).
    Keep,
    /// Release when the sized arguments (strings, bytes, lists) add up to at least `bytes`.
    ReleaseAtSize { bytes: usize },
    /// Always release (`antweft: release-gil`). A writable bytes-like argument still
    /// keeps it, and writable numeric buffers are copied first.
    Release,
}

/// An annotation that overrides the GIL policy for one function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum GilMark {
    /// `antweft: keep-gil`
    KeepGil,
    /// `antweft: release-gil`
    ReleaseGil,
}

impl GilMark {
    /// The annotation as written, e.g. `keep-gil`.
    pub fn as_str(self) -> &'static str {
        match self {
            GilMark::KeepGil => "keep-gil",
            GilMark::ReleaseGil => "release-gil",
        }
    }
}

impl Gil {
    /// Rule 7's policy for a Rust or C function. (Go and callbacks always release; and.)
    pub fn for_params(params: &[Param]) -> Gil {
        // A callback may be called from threads the function starts, which need the GIL to run
        // Python: the call must give it up (the GIL policy).
        if params.iter().any(|p| matches!(p.ty, Type::Callback { .. })) {
            return Gil::Release;
        }
        if params.iter().any(|p| p.ty.is_sized_data()) {
            Gil::ReleaseAtSize {
                bytes: GIL_RELEASE_BYTES,
            }
        } else {
            Gil::Keep
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Gil::Keep => "keeps the GIL".into(),
            Gil::ReleaseAtSize { bytes } => format!("releases the GIL from {} KiB", bytes / 1024),
            Gil::Release => "releases the GIL".into(),
        }
    }
}

/// One parameter of an exported function.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Param {
    pub name: String,
    pub ty: Type,
    /// The type as written in the source language, e.g. `&str`; generators need the exact form.
    pub native: String,
    /// C only: a pointer followed by its length, e.g. `const uint8_t *data, size_t len`, is one
    /// Python parameter. This is the length's C type and its range.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub length: Option<Length>,
    /// For a callback parameter: how the function pointer carries the Python callable.
    #[serde(skip_serializing_if = "CallbackStyle::is_context")]
    pub callback: CallbackStyle,
    /// C only: an out-parameter (`PacketMeta *out_meta`, last in the list). Python doesn't pass
    /// it; the function returns it, after its own result.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub out: bool,
    /// An array parameter's sizes, one per dimension (C and Go name them in
    /// `antweft: array img[h][w][3]`; Rust's are [`Dim::Any`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub dims: Vec<Dim>,
    /// A size Python doesn't pass: it comes from an array's shape.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shape: Option<ShapeOf>,
}

/// How a callback parameter carries a Python function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub enum CallbackStyle {
    /// A Rust closure, a Go func, or C's `R (*f)(A.., void *ctx)` with its context: the usual way.
    #[default]
    Context,
    /// A plain C function pointer with no context, valid for the call. `nullable`: `None` is NULL.
    Bare { nullable: bool },
    /// A plain C function pointer the function stores (at `line` of its file) and calls later:
    /// it stays alive until the function is called again with another one, or with `None`.
    Kept { line: usize },
}

impl CallbackStyle {
    pub fn is_context(&self) -> bool {
        *self == CallbackStyle::Context
    }

    /// May Python pass `None` (a NULL function pointer)?
    pub fn nullable(&self) -> bool {
        matches!(
            self,
            CallbackStyle::Bare { nullable: true } | CallbackStyle::Kept { .. }
        )
    }
}

impl Param {
    pub fn new(name: impl Into<String>, ty: Type, native: impl Into<String>) -> Param {
        Param {
            name: name.into(),
            ty,
            native: native.into(),
            length: None,
            callback: Default::default(),
            out: false,
            dims: Vec::new(),
            shape: None,
        }
    }

    /// Does Python pass it? Not out-parameters, nor sizes taken from an array's shape.
    pub fn is_python_arg(&self) -> bool {
        !self.out && self.shape.is_none()
    }

    /// Go only: a leading `ctx context.Context`. The extension passes a cancel token in its place
    /// (Python's awaitable wrapper supplies it), so Python's signature doesn't show it.
    pub fn is_go_context(&self) -> bool {
        self.native.trim() == "context.Context"
    }

    /// Shown in Python's signature: a Python argument other than a Go context's token.
    pub fn is_shown(&self) -> bool {
        self.is_python_arg() && !self.is_go_context()
    }

    /// Its Python type, as `check` shows it: an array with its shape, `NDArray[float32, (h, w, 3)]`.
    pub fn python_type(&self) -> String {
        match &self.ty {
            Type::Array { item, .. }
                if !self.dims.is_empty() && !self.dims.iter().all(|d| *d == Dim::Any) =>
            {
                let dims: Vec<String> = self.dims.iter().map(Dim::shown).collect();
                let comma = if dims.len() == 1 { "," } else { "" };
                format!("NDArray[{}, ({}{comma})]", item.numpy_dtype(), dims.join(", "))
            }
            t => codec_python(&self.native).unwrap_or_else(|| t.python()),
        }
    }
}

/// The separate length argument of a C pointer + length pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Length {
    /// As written, e.g. `size_t` or `int`.
    pub native: String,
    /// Its integer type, which bounds the size Python may pass.
    pub ty: Type,
}

/// How a method takes its object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Receiver {
    /// `&self`: reads it (any number at once).
    Shared,
    /// `&mut self`: changes it (one at a time).
    Mut,
}

/// A method of a class.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Method {
    pub receiver: Receiver,
    pub function: Function,
}

/// A native type with methods, which becomes a Python class.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Class {
    pub name: String,
    /// The file it's in, when the module spans several (a Go module folder).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,
    /// 1-based line of the type's definition.
    pub line: usize,
    /// `new`: what `Class(...)` calls.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub constructor: Option<Function>,
    pub methods: Vec<Method>,
    /// Functions without `self`: class methods when they return the class, else static.
    pub statics: Vec<Function>,
    /// C only: the user's function that frees one object (`counter_free`), run when Python is
    /// done with it. Rust and Go objects are freed by generated code.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drop: Option<String>,
}

/// One exported function.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Function {
    pub name: String,
    /// The file it's in, when the module spans several (a Go module folder).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,
    pub params: Vec<Param>,
    /// `None` when the function returns nothing.
    pub result: Option<Type>,
    /// The return type as written in the source language, if any.
    pub native_result: Option<String>,
    /// 1-based line of the function's name in the user's file.
    pub line: usize,
    pub gil: Gil,
    /// C only: the function to call when its Python name differs, e.g. `counter_add` for the
    /// method `add` of class `Counter`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_name: Option<String>,
    /// The annotation that set `gil`, if one did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gil_mark: Option<GilMark>,
    /// Things the user should know that don't stop the function from working, e.g. C `long`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// C only: a returned `char *` or array is freed after copying (`/* antweft: owned */`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub frees_result: bool,
    /// C only: a returned array's length comes back through the last parameter, a pointer to
    /// this integer type (`double *evens(size_t n, size_t *out_len)`). It isn't a Python
    /// parameter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result_len: Option<Length>,
    /// Go only: an `//export` function whose signature uses cgo types. It's a C function in the
    /// Go library, so Python calls it through its C signature, as for C files.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub c_export: bool,
    /// The function's doc comment, as plain text: its Python docstring after the signature.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    /// C only: the library's own function that frees a returned buffer, called after copying it
    /// (`core_free_buffer` for `core_build_digest_packet`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub free_with: Option<String>,
    /// Rust only: this is the destructor of the class named here (`rust_free_report` for
    /// `*mut AnalysisReport`). Called from Python, it closes the object, which frees it once;
    /// with `None` it does nothing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closes: Option<String>,
    /// Rust only: an `async fn`. Python awaits it; the call runs it to completion on a worker
    /// thread, with the GIL released.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub is_async: bool,
    /// An array result's sizes, one per dimension (see [`Dim`]); empty for Rust, whose arrays
    /// carry their shape.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub result_dims: Vec<Dim>,
}

impl Function {
    pub fn new(
        name: String,
        params: Vec<Param>,
        result: Option<Type>,
        native_result: Option<String>,
        line: usize,
    ) -> Function {
        let gil = Gil::for_params(&params);
        Function {
            name,
            params,
            result,
            native_result,
            line,
            gil,
            native_name: None,
            gil_mark: None,
            warnings: Vec::new(),
            frees_result: false,
            result_len: None,
            c_export: false,
            doc: None,
            free_with: None,
            closes: None,
            file: None,
            is_async: false,
            result_dims: Vec::new(),
        }
    }

    /// Applies `antweft: keep-gil` or `antweft: release-gil`.
    pub fn mark_gil(&mut self, mark: GilMark) {
        self.gil = match mark {
            GilMark::KeepGil => Gil::Keep,
            GilMark::ReleaseGil => Gil::Release,
        };
        self.gil_mark = Some(mark);
    }

    /// The GIL policy as `check` shows it, naming the annotation if one set it.
    pub fn gil_text(&self) -> String {
        match self.gil_mark {
            Some(m) => format!("{} (antweft: {})", self.gil.describe(), m.as_str()),
            None => self.gil.describe(),
        }
    }

    /// Reads the GIL annotations a scanner found and applies them; both at once is a warning.
    pub fn apply_gil_marks(&mut self, keep: bool, release: bool) {
        match (keep, release) {
            (true, true) => self.warnings.push(
                "`antweft: keep-gil` and `antweft: release-gil` contradict each other; both ignored".into(),
            ),
            (true, false) => self.mark_gil(GilMark::KeepGil),
            (false, true) => self.mark_gil(GilMark::ReleaseGil),
            (false, false) => {}
        }
    }

    /// Does any parameter or the result use a type new in M2?
    pub fn uses_m2_types(&self) -> bool {
        self.params.iter().any(|p| p.ty.uses_m2_types())
            || self.result.as_ref().is_some_and(Type::uses_m2_types)
    }

    /// The function as Python sees it, e.g. `add(a: int, b: int) -> int`.
    pub fn python_signature(&self) -> String {
        let params: Vec<String> = self
            .params
            .iter()
            .filter(|p| p.is_shown())
            .map(|p| {
                let none = if p.callback.nullable() { " | None" } else { "" };
                format!("{}: {}{none}", p.name, p.python_type())
            })
            .collect();
        let ret = self.python_result();
        let raises = if matches!(self.result, Some(Type::Result { .. })) {
            ", raises antweft.NativeError"
        } else {
            ""
        };
        format!("{}({}) -> {ret}{raises}", self.name, params.join(", "))
    }
}

impl Function {
    /// What Python gets back: the result, or with out-parameters a tuple of the result (unless
    /// it's `None` or a status) and each out value.
    pub fn python_result(&self) -> String {
        if let Some(t) = self.native_result.as_deref().and_then(codec_python) {
            return t;
        }
        let outs: Vec<String> = self
            .params
            .iter()
            .filter(|p| p.out)
            .map(|p| p.ty.python())
            .collect();
        let own = match &self.result {
            None | Some(Type::Result { ok: None, .. }) => None,
            Some(Type::Array { item, .. }) if !self.result_dims.is_empty() => {
                let dims: Vec<String> = self.result_dims.iter().map(Dim::shown).collect();
                let comma = if dims.len() == 1 { "," } else { "" };
                Some(format!(
                    "NDArray[{}, ({}{comma})]",
                    item.numpy_dtype(),
                    dims.join(", ")
                ))
            }
            Some(Type::Result { ok: Some(t), .. }) => Some(t.python()),
            Some(t) => Some(t.python()),
        };
        match (own, outs.len()) {
            (own, 0) => own.unwrap_or_else(|| "None".into()),
            (None, 1) => outs[0].clone(),
            (None, _) => format!("tuple[{}]", outs.join(", ")),
            (Some(o), _) => format!("tuple[{o}, {}]", outs.join(", ")),
        }
    }
}

/// The Python type of a C++ list of strings or map, which crosses as a byte payload whose C type
/// is `aw_codec_<kind>` (see `antweft._codec`): `list[str]`, `dict[str, int]`, ...
pub fn codec_python(native: &str) -> Option<String> {
    let at = native.find("aw_codec_")?;
    let kind: String = native[at + "aw_codec_".len()..]
        .chars()
        .take_while(|c| c.is_alphanumeric())
        .collect();
    let one = |c: char| match c {
        's' => "str",
        'i' => "int",
        'f' => "float",
        _ => "bool",
    };
    let mut k = kind.chars();
    match (k.next()?, k.next(), k.next()) {
        ('l', Some('s'), None) => Some("list[str]".into()),
        ('m', Some(a), Some(b)) => Some(format!("dict[{}, {}]", one(a), one(b))),
        _ => None,
    }
}

/// A function Antweft found but can't carry yet, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Skipped {
    pub name: String,
    /// The file it's in, when the module spans several (a Go module folder).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,
    pub line: usize,
    pub reason: String,
    /// What the user can do about it, when there's something useful to say.
    pub hint: Option<String>,
}

/// Everything Antweft knows about one source file, which becomes one Python module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Module {
    /// The Python module name: `fast.rs` is `import fast`.
    pub name: String,
    pub lang: Lang,
    /// The file, relative to the scanned folder.
    pub path: PathBuf,
    pub functions: Vec<Function>,
    pub skipped: Vec<Skipped>,
    /// Go only: the file's `package` name, which the generated wrappers import.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub go_package: Option<String>,
    /// Native types with methods: Python classes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub classes: Vec<Class>,
    /// Rust only: a crate folder with its own `Cargo.toml`; `path` is then the
    /// crate's root file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cargo: Option<CrateInfo>,
    /// Go only: a module folder with its own `go.mod`; `path` is then one of its
    /// files, and each function, class and skip names its own file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub go_mod: Option<GoModInfo>,
    /// C and C++ only: a library folder (`include/` plus several sources) built as one module;
    /// `path` is then one of its sources, and each function, class and skip names its header.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub c_lib: Option<CLibInfo>,
}

impl Module {
    /// Where an item is, for messages: its own file in a module spanning several (a Go module
    /// folder), else the module's.
    pub fn where_is(&self, file: Option<&PathBuf>) -> String {
        file.unwrap_or(&self.path).to_string_lossy().replace('\\', "/")
    }
}

/// A C or C++ library folder built as one module: several sources, an API in headers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CLibInfo {
    /// The folder, relative to the project.
    pub dir: PathBuf,
    /// Every source file, relative to the project.
    pub sources: Vec<PathBuf>,
    /// The headers Python's API comes from, relative to the project.
    pub api: Vec<PathBuf>,
    /// Folders on the include path (`include/`), relative to the project.
    pub include_dirs: Vec<PathBuf>,
}

impl CLibInfo {
    /// Whether any source is C++ (then the library links with the C++ compiler).
    pub fn is_cpp(&self) -> bool {
        self.sources
            .iter()
            .any(|s| matches!(s.extension().and_then(|e| e.to_str()), Some("cpp" | "cc" | "cxx")))
    }
}

/// A Go module folder with its own `go.mod`, built from it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GoModInfo {
    /// The folder, relative to the project.
    pub dir: PathBuf,
    /// Its `module` path, which the wrappers import.
    pub path: String,
}

/// A crate folder with its own `Cargo.toml`, built from that manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CrateInfo {
    /// The folder, relative to the project.
    pub dir: PathBuf,
    /// `[package] name`, which a dependency names.
    pub package: String,
    /// The library target's name (`my_lib` for package `my-lib`), which rustc's messages name.
    pub lib: String,
}

impl Module {
    /// The records and enums the exported functions use, in a stable order (dependencies first).
    pub fn definitions(&self) -> Vec<Definition<'_>> {
        let mut out = Vec::new();
        for f in &self.functions {
            for p in &f.params {
                p.ty.definitions(&mut out);
            }
            if let Some(r) = &f.result {
                r.definitions(&mut out);
            }
        }
        out
    }
}

/// A kept callback can be fired by any native function, from any thread,
/// even one with no callback parameter (the shared native core lets Rust and Go call into C). If
/// such a call kept the GIL while a thread it waits for fires the callback, both would wait for
/// ever. So once a project has a kept callback, every function releases the GIL during its call,
/// except where the user marked `antweft: keep-gil`. Returns whether anything changed.
pub fn release_gil_for_kept_callbacks(modules: &mut [Module]) -> bool {
    let kept = |f: &Function| {
        f.params
            .iter()
            .any(|p| matches!(p.callback, CallbackStyle::Kept { .. }))
    };
    let any = modules.iter().any(|m| {
        m.functions.iter().any(kept)
            || m.classes.iter().any(|c| {
                c.methods.iter().any(|x| kept(&x.function))
                    || c.statics.iter().any(kept)
                    || c.constructor.as_ref().is_some_and(kept)
            })
    });
    if !any {
        return false;
    }
    release_gil_everywhere(modules);
    true
}

/// Every function releases the GIL during its call, except where the user marked
/// `antweft: keep-gil`: for projects whose native code may call Python from its own threads
/// (kept callbacks, `@antweft.export` functions), where a kept GIL could deadlock.
pub fn release_gil_everywhere(modules: &mut [Module]) {
    let release = |f: &mut Function| {
        if f.gil_mark.is_none() {
            f.gil = Gil::Release;
        }
    };
    for m in modules.iter_mut() {
        m.functions.iter_mut().for_each(release);
        for c in &mut m.classes {
            c.methods.iter_mut().for_each(|x| release(&mut x.function));
            c.statics.iter_mut().for_each(release);
            if let Some(k) = &mut c.constructor {
                release(k);
            }
        }
    }
}

/// A doc comment's lines as a docstring: common indentation and trailing blank lines removed,
/// and Antweft's own markers (`antweft: skip`, `//export`) left out. `None` if nothing is left.
pub fn doc_text<'a>(lines: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let kept: Vec<&str> = lines
        .into_iter()
        .filter(|l| {
            let t = l.trim();
            !t.starts_with("antweft:") && !t.starts_with("export ") && !t.starts_with("go:")
        })
        .collect();
    let indent = kept
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.len() - l.trim_start().len())
        .min()
        .unwrap_or(0);
    let mut out: Vec<String> = kept
        .iter()
        .map(|l| l.get(indent..).unwrap_or("").trim_end().to_string())
        .collect();
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    while out.first().is_some_and(|l| l.is_empty()) {
        out.remove(0);
    }
    (!out.is_empty()).then(|| out.join("\n"))
}

/// The `cargo` block in a Rust file's opening doc comment:
///
/// ```text
/// //! ```cargo
/// //! [dependencies]
/// //! serde = "1"
/// //! ```
/// ```
///
/// Returns the TOML inside and the 1-based line of its first line, or `None` when the file has
/// no block. Only the comment lines at the top of the file count. An opening fence with no
/// closing one is an error: `(line, message)`.
pub fn cargo_block(text: &str) -> Result<Option<(usize, String)>, (usize, String)> {
    let mut open: Option<(usize, Vec<String>)> = None;
    for (n, line) in text.lines().enumerate() {
        let t = line.trim();
        if t.is_empty() && open.is_none() {
            continue;
        }
        let Some(comment) = t.strip_prefix("//") else {
            break;
        };
        let inner = comment.strip_prefix('!');
        match &mut open {
            None => {
                if let Some(inner) = inner
                    && inner.trim() == "```cargo"
                {
                    open = Some((n + 1, Vec::new()));
                }
            }
            Some((start, lines)) => {
                let Some(inner) = inner else { break };
                if inner.trim() == "```" {
                    return Ok(Some((*start + 1, lines.join("\n"))));
                }
                // `//! serde = "1"`: drop the one space after `//!`.
                lines.push(inner.strip_prefix(' ').unwrap_or(inner).to_string());
            }
        }
    }
    match open {
        Some((start, _)) => Err((start, "the ```cargo block has no closing ``` line".to_string())),
        None => Ok(None),
    }
}

/// One `// antweft: require <module> <version>` line from a Go file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoRequire {
    /// 1-based.
    pub line: usize,
    pub module: String,
    pub version: String,
}

/// The `// antweft: require` lines before a Go file's `package` clause. A line with a missing
/// or malformed version is an error: `(line, message)`.
pub fn go_requires(text: &str) -> Result<Vec<GoRequire>, (usize, String)> {
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let t = line.trim();
        if t.starts_with("package ") || t == "package" {
            break;
        }
        let Some(comment) = t.strip_prefix("//") else {
            continue;
        };
        let Some(rest) = comment.trim().strip_prefix("antweft:") else {
            continue;
        };
        let Some(args) = rest.trim().strip_prefix("require") else {
            continue;
        };
        let words: Vec<&str> = args.split_whitespace().collect();
        let usage = "write it as `// antweft: require <module> <version>`, e.g. \
                     `// antweft: require github.com/google/uuid v1.6.0`";
        match words.as_slice() {
            [module, version]
                if version.starts_with('v') && version[1..].starts_with(|c: char| c.is_ascii_digit()) =>
            {
                out.push(GoRequire {
                    line: n + 1,
                    module: module.to_string(),
                    version: version.to_string(),
                });
            }
            [_, version] => {
                return Err((
                    n + 1,
                    format!("`{version}` isn't a Go module version (they look like `v1.2.3`); {usage}"),
                ));
            }
            [_] => return Err((n + 1, format!("the require line has no version; {usage}"))),
            _ => return Err((n + 1, usage.to_string())),
        }
    }
    Ok(out)
}

/// The Rust editions a file may choose with `// antweft: edition = "2021"`.
pub const EDITIONS: &[&str] = &["2015", "2018", "2021", "2024"];

/// The edition a Rust file chose in its leading comments (`// antweft: edition = "2021"`,
/// quotes optional), with its 1-based line; `None` means Antweft's default. Only the comment
/// lines at the top count, so the marker can't hide in the middle of the code.
pub fn chosen_edition(text: &str) -> Option<(usize, String)> {
    for (n, line) in text.lines().enumerate() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let Some(comment) = t.strip_prefix("//") else {
            break;
        };
        let comment = comment.trim_start_matches(['/', '!']).trim();
        if let Some(rest) = comment.strip_prefix("antweft:")
            && let Some(v) = rest.trim().strip_prefix("edition")
        {
            let v = v.trim().trim_start_matches('=').trim().trim_matches('"');
            return Some((n + 1, v.to_string()));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(name: &str, ty: Type) -> Param {
        Param::new(name, ty, "")
    }

    const I64: Type = Type::Int {
        signed: true,
        bits: 64,
    };

    #[test]
    fn python_signature() {
        let f = Function::new("add".into(), vec![p("a", I64), p("b", I64)], Some(I64), None, 1);
        assert_eq!(f.python_signature(), "add(a: int, b: int) -> int");
        let g = Function::new("log".into(), vec![p("msg", Type::String)], None, None, 1);
        assert_eq!(g.python_signature(), "log(msg: str) -> None");
        let r = Type::Result {
            ok: Some(Box::new(Type::Float { bits: 64 })),
            err: Box::new(Type::String),
        };
        let h = Function::new("parse".into(), vec![p("s", Type::String)], Some(r), None, 1);
        assert_eq!(
            h.python_signature(),
            "parse(s: str) -> float, raises antweft.NativeError"
        );
    }

    #[test]
    fn gil_policy_follows_rule_7() {
        assert_eq!(Gil::for_params(&[p("a", I64), p("b", Type::Bool)]), Gil::Keep);
        assert_eq!(Gil::for_params(&[]), Gil::Keep);
        assert_eq!(
            Gil::for_params(&[p("a", I64), p("data", Type::Bytes)]),
            Gil::ReleaseAtSize { bytes: 16384 }
        );
        assert_eq!(
            Gil::for_params(&[p("s", Type::String)]).describe(),
            "releases the GIL from 16 KiB"
        );
    }

    fn point() -> Type {
        Type::Record(Record {
            name: "Point".into(),
            fields: vec![
                Field {
                    name: "x".into(),
                    ty: Type::Float { bits: 64 },
                    native: "f64".into(),
                    len: None,
                    shape: Vec::new(),
                },
                Field {
                    name: "y".into(),
                    ty: Type::Float { bits: 64 },
                    native: "f64".into(),
                    len: None,
                    shape: Vec::new(),
                },
            ],
            line: 1,
            union: false,
        })
    }

    fn color() -> Type {
        Type::Enum(Enum {
            name: "HTTPColor".into(),
            variants: vec![
                Variant {
                    name: "Red".into(),
                    value: 0,
                },
                Variant {
                    name: "Green".into(),
                    value: 5,
                },
            ],
            line: 4,
        })
    }

    #[test]
    fn m2_types_in_python_and_wit() {
        let pts = Type::List {
            item: Box::new(point()),
            borrowed: true,
        };
        let maybe = Type::Option {
            some: Box::new(point()),
        };
        let f = Function::new(
            "centroid".into(),
            vec![p("points", pts.clone())],
            Some(maybe.clone()),
            None,
            1,
        );
        assert_eq!(
            f.python_signature(),
            "centroid(points: list[Point]) -> Point | None"
        );
        assert_eq!(pts.wit(), "list<point>");
        assert_eq!(maybe.wit(), "option<point>");
        assert_eq!(color().wit(), "http-color");
        assert_eq!(
            Type::List {
                item: Box::new(Type::List {
                    item: Box::new(I64),
                    borrowed: false
                }),
                borrowed: false
            }
            .python(),
            "list[list[int]]"
        );
        assert!(f.uses_m2_types());
        assert!(!Function::new("add".into(), vec![p("a", I64)], Some(I64), None, 1).uses_m2_types());
        let r = Type::Result {
            ok: Some(Box::new(color())),
            err: Box::new(Type::String),
        };
        assert!(r.uses_m2_types());
    }

    #[test]
    fn lists_and_records_of_data_are_sized_for_rule_7() {
        assert!(
            Type::List {
                item: Box::new(I64),
                borrowed: false
            }
            .is_sized_data()
        );
        assert!(!point().is_sized_data(), "a record of numbers is cheap");
        let named = Type::Record(Record {
            name: "Named".into(),
            fields: vec![Field {
                name: "n".into(),
                ty: Type::String,
                native: "String".into(),
                len: None,
                shape: Vec::new(),
            }],
            line: 1,
            union: false,
        });
        assert!(named.is_sized_data());
        assert!(!color().is_sized_data());
        assert_eq!(Gil::for_params(&[p("p", point()), p("c", color())]), Gil::Keep);
    }

    #[test]
    fn definitions_are_collected_once_dependencies_first() {
        let line = Type::Record(Record {
            name: "Line".into(),
            fields: vec![
                Field {
                    name: "a".into(),
                    ty: point(),
                    native: "Point".into(),
                    len: None,
                    shape: Vec::new(),
                },
                Field {
                    name: "b".into(),
                    ty: point(),
                    native: "Point".into(),
                    len: None,
                    shape: Vec::new(),
                },
                Field {
                    name: "c".into(),
                    ty: color(),
                    native: "HTTPColor".into(),
                    len: None,
                    shape: Vec::new(),
                },
            ],
            line: 2,
            union: false,
        });
        let m = Module {
            go_package: None,
            classes: Vec::new(),
            name: "fast".into(),
            lang: Lang::Rust,
            path: "fast.rs".into(),
            functions: vec![Function::new(
                "f".into(),
                vec![p("l", line), p("p", point())],
                None,
                None,
                9,
            )],
            skipped: vec![],
            cargo: None,
            go_mod: None,
            c_lib: None,
        };
        let names: Vec<&str> = m
            .definitions()
            .iter()
            .map(|d| match d {
                Definition::Record(r) => r.name.as_str(),
                Definition::Enum(e) => e.name.as_str(),
            })
            .collect();
        assert_eq!(names, vec!["Point", "HTTPColor", "Line"]);
    }

    #[test]
    fn wit_spelling() {
        assert_eq!(I64.wit(), "s64");
        assert_eq!(
            Type::Int {
                signed: false,
                bits: 8
            }
            .wit(),
            "u8"
        );
        assert_eq!(Type::Bytes.wit(), "list<u8>");
        let r = Type::Result {
            ok: None,
            err: Box::new(Type::String),
        };
        assert_eq!(r.wit(), "result<_, string>");
    }

    #[test]
    fn cargo_blocks() {
        let text = "// antweft: edition = \"2021\"\n//! Docs.\n//! ```cargo\n//! [dependencies]\n//!serde = \"1\"\n//! ```\npub fn f() {}\n";
        assert_eq!(
            cargo_block(text),
            Ok(Some((4, "[dependencies]\nserde = \"1\"".to_string())))
        );
        assert_eq!(cargo_block("pub fn f() {}\n"), Ok(None));
        // Only the opening comment counts.
        assert_eq!(cargo_block("pub fn f() {}\n//! ```cargo\n//! ```\n"), Ok(None));
        assert!(cargo_block("//! ```cargo\n//! [dependencies]\npub fn f() {}\n").is_err_and(|(l, _)| l == 1));
    }

    #[test]
    fn go_require_lines() {
        let text = "// antweft: require github.com/google/uuid v1.6.0\n//antweft:require a.b/c v0.1.0-pre\npackage x\n// antweft: require late v1.0.0\n";
        let r = go_requires(text).unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!(
            (r[0].line, r[0].module.as_str(), r[0].version.as_str()),
            (1, "github.com/google/uuid", "v1.6.0")
        );
        assert_eq!(r[1].module, "a.b/c");
        assert!(go_requires("// antweft: require a.b/c\npackage x\n").is_err_and(|(l, _)| l == 1));
        assert!(go_requires("// antweft: require a.b/c 1.0\npackage x\n").is_err());
        assert_eq!(go_requires("package x\n"), Ok(vec![]));
    }
}

#[cfg(test)]
mod array_spec_tests {
    use super::*;

    #[test]
    fn array_specs_parse_names_sizes_and_mut() {
        let got = parse_array_specs(" img[h][w][3], mut out[h][w], return[n]").unwrap();
        assert_eq!(got.len(), 3);
        assert_eq!(
            got[0].dims,
            vec![Dim::Param("h".into()), Dim::Param("w".into()), Dim::Fixed(3)]
        );
        assert!(got[1].mutable && !got[0].mutable);
        assert_eq!(got[2].name, "return");
        for bad in [
            "img",
            "img[h",
            "img[h+1]",
            "[n]",
            "img[n] x",
            "a[1][2][3][4][5][6][7][8][9]",
        ] {
            assert!(parse_array_specs(bad).is_err(), "{bad}");
        }
    }
}
