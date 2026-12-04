//! The C wrapper around each native function: parsing arguments, the GIL policy (the GIL policy),
//! the call itself, and turning its result into Python.

use super::*;

/// Writes the size sum and returns the GIL policy's release condition for a call taking `str`/`bytes`.
///
/// Writable buffers (`bytearray`, a writable `memoryview`) keep the GIL whatever their size:
/// with it released, another Python thread could write into the buffer while native code reads
/// it, which for a Rust `&[u8]` is undefined behaviour.
/// Holding the GIL keeps the call zero-copy and stops other Python threads for its duration.
///
/// `bytes` is the GIL policy's threshold; `None` always releases (`antweft: release-gil`), still
/// keeping the GIL for a writable bytes-like argument and copying writable numeric buffers.
pub(super) fn gil_release(s: &mut String, f: &Function, bytes: Option<usize>) -> String {
    // Writable bytes the GIL can't protect get a private copy: with a callback the
    // GIL is released, and free-threaded Python has none.
    for (i, p) in f.params.iter().enumerate() {
        if p.ty == Type::Bytes {
            let _ = writeln!(
                s,
                "    if (!v{i}.readonly && (AW_NO_GIL || {}) && aw_private_bytes(&v{i}, &o{i}) < 0) goto done;",
                u8::from(has_callback(f))
            );
        }
    }
    let mut sizes = Vec::new();
    let mut read_only = Vec::new();
    for (i, p) in f.params.iter().enumerate().filter(|(_, p)| p.is_python_arg()) {
        match p.ty {
            Type::String => sizes.push(format!("(size_t)v{i}_n")),
            Type::Bytes => {
                sizes.push(format!("(size_t)v{i}.len"));
                read_only.push(format!("v{i}.readonly"));
            }
            _ => {}
        }
    }
    // Copied lists are private to the call; pinned `bytes` items that are writable keep the GIL.
    if uses_arena(f) {
        sizes.push("ar.bytes".into());
        read_only.push("!ar.writable".into());
    }
    let threshold = match bytes {
        Some(bytes) if !sizes.is_empty() => {
            let _ = writeln!(s, "    size_t size = {};", sizes.join(" + "));
            Some(format!("size >= {bytes}"))
        }
        _ => None,
    };
    if uses_arena(f) {
        let when = threshold
            .as_ref()
            .map_or(String::new(), |t| format!("({t} || ar.copy_writable) && "));
        let _ = writeln!(
            s,
            "    if ({when}ar.nshared && aw_unshare(&ar) < 0) goto done; /* copy-then-release */"
        );
    }
    let mut cond = threshold.unwrap_or_else(|| "1".into());
    // A callback may run on a thread the function starts: holding the GIL would deadlock it
    // . A pinned buffer can't be freed or resized meanwhile, only read while Python runs.
    if has_callback(f) {
        return "1".into();
    }
    for r in read_only {
        cond.push_str(&format!(" && {r}"));
    }
    cond
}

/// A call that keeps the GIL relies on it to keep writable buffers still. Free-threaded Python
/// has no GIL, so there the call reads private copies of them instead.
pub(super) fn keep_gil_privacy(s: &mut String, f: &Function) {
    for (i, p) in f.params.iter().enumerate() {
        if p.ty == Type::Bytes {
            let _ = writeln!(
                s,
                "    if (AW_NO_GIL && !v{i}.readonly && aw_private_bytes(&v{i}, &o{i}) < 0) goto done;"
            );
        }
    }
    if uses_arena(f) {
        let _ = writeln!(
            s,
            "    if (AW_NO_GIL && ar.nshared && aw_unshare(&ar) < 0) goto done;"
        );
    }
}

pub(super) fn has_callback(f: &Function) -> bool {
    f.params.iter().any(|p| matches!(p.ty, Type::Callback { .. }))
}

/// Does the call convert a parameter through the per-call arena (lists, options, enums)?
pub(super) fn uses_arena(f: &Function) -> bool {
    f.params.iter().any(|p| {
        matches!(
            p.ty,
            Type::List { .. }
                | Type::Option { .. }
                | Type::Enum(_)
                | Type::Record(_)
                | Type::Map { .. }
                | Type::Set { .. }
                | Type::Object { .. }
                | Type::Array { .. }
        )
    })
}

/// Declarations for parameter `i`'s converted value(s).
pub(super) fn declare_arg(s: &mut String, t: &Type, i: usize) {
    let _ = match t {
        Type::Bool => writeln!(s, "    bool v{i} = 0;"),
        Type::Float { .. } => writeln!(s, "    double v{i} = 0;"),
        Type::Int { signed: true, .. } => writeln!(s, "    long long v{i} = 0;"),
        Type::Int { signed: false, .. } => writeln!(s, "    unsigned long long v{i} = 0;"),
        Type::String => writeln!(s, "    const char *v{i} = NULL;\n    Py_ssize_t v{i}_n = 0;"),
        Type::Bytes => writeln!(s, "    Py_buffer v{i} = {{0}};\n    void *o{i} = NULL;"),
        Type::List { .. } | Type::Option { .. } | Type::Record(_) | Type::Map { .. } | Type::Set { .. } => {
            writeln!(s, "    {} v{i};\n    memset(&v{i}, 0, sizeof v{i});", c_type(t))
        }
        Type::Enum(_) => writeln!(s, "    {} v{i} = 0;", c_type(t)),
        Type::Object { .. } => writeln!(s, "    void *v{i} = NULL;"),
        Type::Array { .. } => writeln!(s, "    aw_array v{i};\n    memset(&v{i}, 0, sizeof v{i});"),
        Type::Callback { .. } => writeln!(
            s,
            "    aw_cb_ctx cb{i};\n    memset(&cb{i}, 0, sizeof cb{i});\n    aw_callback v{i} = {{0}};"
        ),
        Type::Result { .. } => unreachable!("Result is never a parameter"),
    };
}

/// C statements that convert `args[i]` into `v<i>`; `goto done` on error.
pub(super) fn convert_arg(s: &mut String, f: &Function, i: usize, shown: &str) {
    // Python's argument index: output parameters (v3, v5) aren't passed, and may sit anywhere.
    let a = f.params[..i].iter().filter(|p| p.is_python_arg()).count();
    let p = &f.params[i];
    if matches!(p.ty, Type::Array { .. }) {
        arrays::convert(s, f, i, a, shown);
        return;
    }
    let fname = c_str(shown);
    let aname = c_str(&p.name);
    let call = match &p.ty {
        Type::Bool => format!("aw_bool(args[{a}], {fname}, {aname}, &v{i})"),
        Type::Float { .. } => format!("aw_float(args[{a}], {fname}, {aname}, &v{i})"),
        Type::Int { signed: true, bits } => {
            let (lo, hi) = if *bits == 64 {
                ("LLONG_MIN".to_string(), "LLONG_MAX".to_string())
            } else {
                let hi = (1i128 << (bits - 1)) - 1;
                (format!("({}LL - 1)", -hi), format!("{hi}LL"))
            };
            format!(
                "aw_signed(args[{a}], {fname}, {aname}, \"{}\", {lo}, {hi}, &v{i})",
                rust_name(&p.ty)
            )
        }
        Type::Int { signed: false, bits } => {
            let hi = if *bits == 64 {
                "ULLONG_MAX".to_string()
            } else {
                format!("{}ULL", (1u128 << bits) - 1)
            };
            format!(
                "aw_unsigned(args[{a}], {fname}, {aname}, \"{}\", {hi}, &v{i})",
                rust_name(&p.ty)
            )
        }
        Type::String => format!("aw_str(args[{a}], {fname}, {aname}, &v{i}, &v{i}_n)"),
        Type::Bytes => format!("aw_bytes(args[{a}], {fname}, {aname}, &v{i})"),
        t @ (Type::List { .. }
        | Type::Option { .. }
        | Type::Enum(_)
        | Type::Record(_)
        | Type::Map { .. }
        | Type::Set { .. }) => {
            format!("aw_in_{}(args[{a}], {fname}, {aname}, &ar, &v{i})", mangle(t))
        }
        Type::Object { name, .. } => {
            format!("aw_obj_in(args[{a}], aw_cls_{name}, {fname}, {aname}, &ar, &v{i})")
        }
        Type::Callback { .. } if !f.params[i].callback.is_context() => {
            // A plain function pointer: one of the pool's trampolines, or
            // NULL for None where the native code allows it.
            let id = format!("{}_{i}", c_ident(shown));
            let none = if f.params[i].callback.nullable() {
                format!("    if (args[{a}] == Py_None) {{\n        v{i} = NULL;\n    }} else ")
            } else {
                "    ".to_string()
            }
            .replace("{i}", &i.to_string());
            let what = if f.params[i].callback.nullable() {
                "callable or None"
            } else {
                "callable"
            };
            let _ = writeln!(
                s,
                "{none}{{\n        if (!PyCallable_Check(args[{a}])) {{\n            PyErr_Format(PyExc_TypeError, \"%s() argument '%s' must be {what}, not %.100s\", {fname}, {aname}, AW_TNAME(Py_TYPE(args[{a}])));\n            goto done;\n        }}\n        \
                 if (!(cb{i}s = aw_slotted_new(args[{a}]))) goto done;\n        \
                 if ((k{i} = aw_slot_take(aw_slots_{id}, cb{i}s, {fname}, {aname})) < 0) goto done;\n        \
                 v{i} = (void *)aw_bare_{id}_fns[k{i}];\n    }}"
            );
            return;
        }
        Type::Callback { .. } => {
            let _ = writeln!(
                s,
                "    if (!PyCallable_Check(args[{a}])) {{\n        PyErr_Format(PyExc_TypeError, \"%s() argument '%s' must be callable, not %.100s\", {fname}, {aname}, AW_TNAME(Py_TYPE(args[{a}])));\n        goto done;\n    }}\n    \
                 cb{i}.fn = args[{a}];\n    v{i}.call = aw_tramp_{}_{i};\n    v{i}.ctx = &cb{i};",
                c_ident(shown)
            );
            return;
        }
        Type::Result { .. } => unreachable!("Result is never a parameter"),
        Type::Array { .. } => unreachable!("converted above"),
    };
    let _ = writeln!(s, "    if ({call} < 0) goto done;");
}

/// The same object twice in one call, where one use changes it, would deadlock on its lock (or,
/// without one, alias a `&mut`): refuse it instead.
pub(super) fn same_object_checks(s: &mut String, f: &Function, callee: &Callee) {
    let mut objects: Vec<(String, String, bool)> = Vec::new(); // (C variable, class, mutable)
    if let Some((class, m)) = &callee.receiver {
        objects.push(("h_self".into(), class.clone(), *m));
    }
    for (i, p) in f.params.iter().enumerate() {
        if let Type::Object { name, mutable } = &p.ty {
            objects.push((format!("v{i}"), name.clone(), *mutable));
        }
    }
    for (a, (va, ca, ma)) in objects.iter().enumerate() {
        for (vb, cb, mb) in &objects[a + 1..] {
            if ca == cb && (*ma || *mb) {
                let _ = writeln!(
                    s,
                    "    if ({va} == {vb}) {{\n        PyErr_SetString(PyExc_ValueError, {});\n        goto done;\n    }}",
                    c_str(&format!(
                        "{}() got the same {ca} twice, and changes one of them; pass a different {ca}",
                        callee.shown
                    ))
                );
            }
        }
    }
}

/// A C identifier from a shown name: `Counter.add` -> `Counter_add`.
pub(super) fn c_ident(shown: &str) -> String {
    shown
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

/// The statement turning the local `out` into `result`.
pub(super) fn to_python(t: &Type, names: &Names) -> String {
    let free = names.free_symbol();
    match t {
        // A new Python object owning the handle; the class's drop function frees it.
        Type::Object { name, .. } => format!(
            "result = aw_obj_out(out, aw_cls_{name}, {});",
            names.drop_symbol(name)
        ),
        Type::Option { some } if matches!(**some, Type::Object { .. }) => {
            let Type::Object { name, .. } = &**some else {
                unreachable!()
            };
            format!(
                "result = out ? aw_obj_out(out, aw_cls_{name}, {}) : Py_NewRef(Py_None);",
                names.drop_symbol(name)
            )
        }
        Type::Bool => "result = PyBool_FromLong(out);".into(),
        Type::Int { signed: true, .. } => "result = PyLong_FromLongLong((long long)out);".into(),
        Type::Int { signed: false, .. } => {
            "result = PyLong_FromUnsignedLongLong((unsigned long long)out);".into()
        }
        Type::Float { .. } => "result = PyFloat_FromDouble((double)out);".into(),
        Type::String => format!("result = aw_text(out);\n    {free}(out);"),
        Type::Bytes => format!(
            "result = PyBytes_FromStringAndSize((const char *)out.ptr, (Py_ssize_t)out.len);\n    {free}(out);"
        ),
        Type::Callback { .. } => unreachable!("callbacks are never returned"),
        Type::Array { item, .. } => {
            let (k, size) = arrays::kind(item);
            format!(
                "result = aw_array_out(&out, '{k}', {size}, {}, AW_WHERE);",
                names.array_free_symbol()
            )
        }
        Type::Result { ok, .. } => match ok.as_deref() {
            Some(t) => to_python(t, names),
            None => "result = Py_NewRef(Py_None);".into(),
        },
        t @ (Type::List { .. }
        | Type::Option { .. }
        | Type::Record(_)
        | Type::Map { .. }
        | Type::Set { .. })
            if needs_free(t) =>
        {
            format!(
                "result = aw_out_{}(out);\n    {}(out); /* Rust frees what it allocated */",
                mangle(t),
                names.list_free_symbol(t)
            )
        }
        t @ (Type::List { .. }
        | Type::Option { .. }
        | Type::Enum(_)
        | Type::Record(_)
        | Type::Map { .. }
        | Type::Set { .. }) => {
            format!("result = aw_out_{}(out);", mangle(t))
        }
    }
}

/// A C string literal. Names are ASCII identifiers, but escape anyway.
pub(super) fn c_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if c.is_ascii_graphic() || c == ' ' => out.push(c),
            c => {
                let mut buf = [0u8; 4];
                for b in c.encode_utf8(&mut buf).bytes() {
                    let _ = write!(out, "\\{b:03o}");
                }
            }
        }
    }
    out.push('"');
    out
}

/// The type `out` has, if the function returns a value.
pub(super) fn out_type(f: &Function) -> Option<String> {
    f.result.as_ref().map(c_type).filter(|t| t != "void")
}

/// `go`: the shim lives in the Go library, so it's a function pointer filled in at import
/// ; otherwise it's linked in (Rust).
/// What a wrapper calls, and how it's shown: a module function, or a class's constructor,
/// static function or method.
pub(crate) struct Callee {
    /// In messages: `add`, or `Counter.add`.
    pub(super) shown: String,
    /// In C names: `add` (`w_add`), or `Counter__add`.
    pub(super) ident: String,
    /// The shim's symbol.
    pub(super) symbol: String,
    /// A method's class and whether it takes `&mut self`.
    pub(super) receiver: Option<(String, bool)>,
}

impl Callee {
    pub(super) fn function(names: &Names, f: &Function) -> Callee {
        Callee {
            shown: f.name.clone(),
            ident: f.name.clone(),
            symbol: names.symbol(&f.name),
            receiver: None,
        }
    }

    pub(super) fn of_class(names: &Names, class: &str, f: &Function, receiver: Option<bool>) -> Callee {
        Callee {
            shown: format!("{class}.{}", f.name),
            ident: format!("{class}__{}", f.name),
            symbol: names.method_symbol(class, &f.name),
            receiver: receiver.map(|m| (class.to_string(), m)),
        }
    }
}

pub(super) fn wrapper(names: &Names, f: &Function, path: &str, go: bool, callee: &Callee) -> String {
    let n = f.params.iter().filter(|p| p.is_python_arg()).count();
    let mut s = trampolines(f, &callee.shown);
    s.push_str(&bare_pools(f, &callee.shown));
    let _ = writeln!(s, "/* {} */", f.python_signature());
    let decl = if go {
        "static int32_t (*{})({});"
    } else {
        "extern int32_t {}({});"
    };
    let receiver_param = if callee.receiver.is_some() { "void *, " } else { "" };
    let _ = writeln!(
        s,
        "{}",
        decl.replacen("{}", &callee.symbol, 1).replacen(
            "{}",
            &format!("{receiver_param}{}", extern_params(f)),
            1
        )
    );
    let _ = writeln!(
        s,
        "static PyObject *w_{}(PyObject *self, PyObject *const *args, Py_ssize_t nargs, PyObject *kwnames) {{",
        callee.ident
    );
    let _ = writeln!(s, "    (void)self;");
    let _ = writeln!(s, "    PyObject *result = NULL;");
    let arena = uses_arena(f) || callee.receiver.is_some();
    if arena {
        let _ = writeln!(s, "    aw_arena ar = {{0}};");
        let _ = writeln!(
            s,
            "    ar.copy_writable = AW_NO_GIL || {};",
            u8::from(has_callback(f))
        );
    }
    if callee.receiver.is_some() {
        let _ = writeln!(s, "    void *h_self = NULL;");
    }
    for (i, p) in f.params.iter().enumerate() {
        if is_bare(p) {
            // A plain function pointer: its context, slot and pointer.
            let _ = writeln!(
                s,
                "    aw_slotted *cb{i}s = NULL;\n    int k{i} = -1;\n    void *v{i} = NULL;"
            );
            if matches!(p.callback, antweft_core::CallbackStyle::Kept { .. }) {
                let _ = writeln!(s, "    int committed{i} = 0;");
            }
        } else if p.shape.is_none() {
            declare_arg(&mut s, &p.ty, i);
        }
    }
    arrays::declare_sizes(&mut s, f);
    if n == 0 {
        let _ = writeln!(s, "    if (nargs || kwnames) {{");
        let _ = writeln!(
            s,
            "        if (aw_parse({}, args, nargs, kwnames, NULL, 0, NULL) < 0) return NULL;",
            c_str(&callee.shown)
        );
        let _ = writeln!(s, "    }}");
    } else {
        let list: Vec<String> = f
            .params
            .iter()
            .filter(|p| p.is_python_arg())
            .map(|p| c_str(&p.name))
            .collect();
        let _ = writeln!(
            s,
            "    static const char *const names[{n}] = {{{}}};",
            list.join(", ")
        );
        let _ = writeln!(s, "    PyObject *argv[{n}];");
        let _ = writeln!(s, "    if (kwnames || nargs != {n}) {{");
        let _ = writeln!(
            s,
            "        if (aw_parse({}, args, nargs, kwnames, names, {n}, argv) < 0) return NULL;",
            c_str(&callee.shown)
        );
        let _ = writeln!(s, "        args = argv;");
        let _ = writeln!(s, "    }}");
    }
    if let Some((class, _)) = &callee.receiver {
        let _ = writeln!(
            s,
            "    if (aw_obj_in(self, aw_cls_{class}, {}, \"self\", &ar, &h_self) < 0) goto done;",
            c_str(&callee.shown)
        );
    }
    for (i, p) in f.params.iter().enumerate() {
        if p.is_python_arg() {
            convert_arg(&mut s, f, i, &callee.shown);
        }
    }
    arrays::check_dims(&mut s, f, &callee.shown);
    same_object_checks(&mut s, f, callee);

    // Sizes taken from arrays aren't passed: the shim reads them from the arrays.
    let mut call_args: Vec<String> = f
        .params
        .iter()
        .enumerate()
        .filter(|(_, p)| p.shape.is_none())
        .map(|(i, p)| pass_arg(&p.ty, i))
        .collect();
    if callee.receiver.is_some() {
        call_args.insert(0, "h_self".into());
    }
    if let Some(t) = out_type(f) {
        let _ = writeln!(s, "    {t} out;");
        call_args.push("&out".into());
    }
    let _ = writeln!(s, "    aw_error err;");
    call_args.push("&err".into());
    let _ = writeln!(s, "    int32_t rc;");
    let call = format!("rc = {}({})", callee.symbol, call_args.join(", "));
    let crash_name = c_str(&format!("{}.{} ({path}:{})", names.module, callee.shown, f.line));
    match f.gil {
        Gil::Keep => {
            let why = if f.gil_mark.is_some() {
                "antweft: keep-gil"
            } else {
                "numbers only: keep the GIL (the GIL policy)"
            };
            keep_gil_privacy(&mut s, f);
            let _ = writeln!(s, "    aw_set_current({crash_name});");
            let _ = writeln!(s, "    {call}; /* {why} */");
        }
        Gil::ReleaseAtSize { bytes } => {
            let release = gil_release(&mut s, f, Some(bytes));
            let _ = writeln!(s, "    aw_set_current({crash_name});");
            let _ = writeln!(s, "    AW_CALL({release}, {call});");
        }
        Gil::Release => {
            let release = gil_release(&mut s, f, None);
            let _ = writeln!(s, "    aw_set_current({crash_name});");
            let _ = writeln!(s, "    AW_CALL({release}, {call}); /* antweft: release-gil */");
        }
    }
    let _ = writeln!(s, "    aw_set_current(NULL);");
    kept_commit(&mut s, f, &callee.shown);
    let where_ = c_str(&format!("{}.{}", names.module, callee.shown));
    let _ = writeln!(s, "    if (rc) {{");
    let _ = writeln!(s, "        aw_fail(rc, &err, {}, {where_});", names.free_symbol());
    let _ = writeln!(s, "        goto done;");
    let _ = writeln!(s, "    }}");
    match &f.result {
        None => {
            let _ = writeln!(s, "    result = Py_NewRef(Py_None);");
        }
        Some(t) => {
            let _ = writeln!(s, "    {}", to_python(t, names).replace("AW_WHERE", &where_));
        }
    }
    let _ = writeln!(s, "done:");
    for (i, p) in f.params.iter().enumerate() {
        if p.ty == Type::Bytes {
            let _ = writeln!(
                s,
                "    if (o{i}) {{\n        PyMem_Free(v{i}.buf);\n        v{i}.buf = o{i};\n    }}\n    if (v{i}.obj) PyBuffer_Release(&v{i});"
            );
        }
    }
    if arena {
        let _ = writeln!(s, "    aw_release(&ar);");
    }
    callback_wins(&mut s, f, &callee.shown);
    let _ = writeln!(s, "    return result;");
    let _ = writeln!(s, "}}");
    s
}

/// The size of the buffer Antweft gives a C function that writes text into a caller-supplied
/// `char *out, size_t cap`.
pub(super) const OUT_TEXT_CAP: usize = 4096;

/// Items in each output array Antweft gives a C function (`int32_t *out_ids, ..., size_t
/// out_cap`).
pub(super) const OUT_ITEMS: usize = 4096;

/// The C prototype the extension uses for the user's function. Fixed-width types are
/// ABI-identical to whatever the user wrote (`long`, `ssize_t`, ...), and exist everywhere.
pub(super) fn c_prototype(f: &Function, native: &str, receiver: bool) -> String {
    let mut ps = Vec::new();
    if receiver {
        ps.push("void *".to_string());
    }
    for p in &f.params {
        match &p.ty {
            Type::Array { item, mutable, .. } => {
                ps.push(format!(
                    "{}{} *",
                    if *mutable { "" } else { "const " },
                    c_type(item)
                ));
                continue;
            }
            t if p.shape.as_ref().is_some_and(|sh| sh.array == "return") => {
                ps.push(format!("{} *", c_type(t)))
            }
            Type::String if p.out => ps.push("char *".to_string()),
            Type::String => ps.push("const char *".to_string()),
            Type::Bytes => ps.push("const void *".to_string()),
            Type::List { item, .. } if p.out => ps.push(format!("{} *", c_type(item))),
            Type::List { item, .. } => ps.push(format!("const {} *", c_type(item))),
            t @ (Type::Record(_) | Type::Int { .. } | Type::Float { .. } | Type::Bool) if p.out => {
                ps.push(format!("{} *", c_type(t)))
            }
            t @ Type::Record(_) if p.native.contains('*') => ps.push(format!("const {} *", c_type(t))),
            Type::Callback { params, result } if !p.callback.is_context() => {
                ps.push(bare_fn_type(params, result.as_deref()));
            }
            Type::Callback { params, result } => {
                ps.push(c_fn_pointer(params, result.as_deref()));
                ps.push("void *".to_string());
            }
            t => ps.push(c_type(t)),
        }
        if let Some(len) = &p.length {
            ps.push(c_type(&len.ty));
        }
    }
    if let Some(len) = &f.result_len {
        ps.push(format!("{} *", c_type(&len.ty)));
    }
    let ret = match &f.result {
        None => "void".to_string(),
        Some(Type::String) => "char *".to_string(),
        Some(Type::List { item, .. } | Type::Array { item, .. }) => format!("{} *", c_type(item)),
        Some(Type::Option { some }) if matches!(**some, Type::Object { .. }) => "void *".to_string(),
        Some(Type::Option { some }) if **some == Type::Bytes => "uint8_t *".to_string(),
        Some(Type::Option { some }) => format!("{} *", c_type(some)),
        Some(Type::Result { err, .. }) => c_type(err),
        Some(t) => c_type(t),
    };
    let params = if ps.is_empty() {
        "void".to_string()
    } else {
        ps.join(", ")
    };
    // A Go `//export`: a pointer, filled from the Go library at import.
    if f.c_export {
        return format!("static {ret} (*{native})({params});");
    }
    format!("extern {ret} {native}({params});")
}

/// A wrapper calling the user's C function directly: there's no shim on the C path.
pub(super) fn wrapper_c(names: &Names, f: &Function, path: &str, callee: &Callee) -> String {
    // Out-parameters and sizes taken from arrays aren't Python arguments.
    let n = f.params.iter().filter(|p| p.is_python_arg()).count();
    let fname = c_str(&callee.shown);
    // The C function itself: `counter_add` for the method `Counter.add`.
    let native = f.native_name.as_deref().unwrap_or(&f.name);
    let mut s = trampolines(f, &callee.shown);
    s.push_str(&bare_pools(f, &callee.shown));
    s.push_str(&c_adapters(f, &callee.shown));
    let _ = writeln!(s, "/* {} */", f.python_signature());
    let _ = writeln!(s, "{}", c_prototype(f, native, callee.receiver.is_some()));
    if let Some(d) = &f.free_with {
        let _ = writeln!(s, "extern void {d}(void *);");
        s.push_str(&arrays::free_with_adapter(f));
    }
    let _ = writeln!(
        s,
        "static PyObject *w_{}(PyObject *self, PyObject *const *args, Py_ssize_t nargs, PyObject *kwnames) {{",
        callee.ident
    );
    let _ = writeln!(s, "    (void)self;");
    let _ = writeln!(s, "    PyObject *result = NULL;");
    let arena = uses_arena(f) || callee.receiver.is_some();
    if arena {
        let _ = writeln!(s, "    aw_arena ar = {{0}};");
        let _ = writeln!(
            s,
            "    ar.copy_writable = AW_NO_GIL || {};",
            u8::from(has_callback(f))
        );
    }
    if callee.receiver.is_some() {
        let _ = writeln!(s, "    void *h_self = NULL;");
    }
    for (i, p) in f.params.iter().enumerate() {
        if is_bare(p) {
            // A plain function pointer: its context, slot and pointer.
            let _ = writeln!(
                s,
                "    aw_slotted *cb{i}s = NULL;\n    int k{i} = -1;\n    void *v{i} = NULL;"
            );
            if matches!(p.callback, antweft_core::CallbackStyle::Kept { .. }) {
                let _ = writeln!(s, "    int committed{i} = 0;");
            }
        } else if p.out && p.ty == Type::String {
            // A text buffer the function fills.
            let _ = writeln!(
                s,
                "    char out{i}[{OUT_TEXT_CAP}];\n    memset(out{i}, 0, sizeof out{i});"
            );
        } else if let (true, Type::List { item, .. }) = (p.out, &p.ty) {
            // An output array the function fills.
            let _ = writeln!(
                s,
                "    {} out{i}[{OUT_ITEMS}];\n    memset(out{i}, 0, sizeof out{i});",
                c_type(item)
            );
        } else if p.out {
            let _ = writeln!(
                s,
                "    {} out{i};\n    memset(&out{i}, 0, sizeof out{i});",
                c_type(&p.ty)
            );
        } else if p.shape.is_none() {
            declare_arg(&mut s, &p.ty, i);
        }
    }
    arrays::declare_sizes(&mut s, f);
    if n == 0 {
        let _ = writeln!(s, "    if (nargs || kwnames) {{");
        let _ = writeln!(
            s,
            "        if (aw_parse({fname}, args, nargs, kwnames, NULL, 0, NULL) < 0) return NULL;"
        );
        let _ = writeln!(s, "    }}");
    } else {
        let list: Vec<String> = f
            .params
            .iter()
            .filter(|p| p.is_python_arg())
            .map(|p| c_str(&p.name))
            .collect();
        let _ = writeln!(
            s,
            "    static const char *const names[{n}] = {{{}}};",
            list.join(", ")
        );
        let _ = writeln!(s, "    PyObject *argv[{n}];");
        let _ = writeln!(s, "    if (kwnames || nargs != {n}) {{");
        let _ = writeln!(
            s,
            "        if (aw_parse({fname}, args, nargs, kwnames, names, {n}, argv) < 0) return NULL;"
        );
        let _ = writeln!(s, "        args = argv;");
        let _ = writeln!(s, "    }}");
    }
    let mut call_args = Vec::new();
    if let Some((class, _)) = &callee.receiver {
        let _ = writeln!(
            s,
            "    if (aw_obj_in(self, aw_cls_{class}, {fname}, \"self\", &ar, &h_self) < 0) goto done;"
        );
        call_args.push("h_self".to_string());
    }
    // Arrays first, so the sizes taken from them are known before the other arguments use them.
    for (i, p) in f.params.iter().enumerate() {
        if matches!(p.ty, Type::Array { .. }) {
            convert_arg(&mut s, f, i, &callee.shown);
        }
    }
    for (i, p) in f.params.iter().enumerate() {
        if p.shape.is_some() {
            call_args.push(arrays::size_arg(p, i));
            continue;
        }
        if let Type::Array { item, mutable, .. } = &p.ty {
            let c = if *mutable { "" } else { "const " };
            call_args.push(format!("({c}{} *)v{i}.ptr", c_type(item)));
            continue;
        }
        if p.out && p.ty == Type::String {
            let cap = p.length.as_ref().map_or("size_t".into(), |l| c_type(&l.ty));
            call_args.push(format!("out{i}"));
            call_args.push(format!("({cap})sizeof out{i}"));
            continue;
        }
        if p.out && matches!(p.ty, Type::List { .. }) {
            call_args.push(format!("out{i}"));
            if let Some(len) = &p.length {
                call_args.push(format!("({}){OUT_ITEMS}", c_type(&len.ty)));
            }
            continue;
        }
        if p.out {
            call_args.push(format!("&out{i}"));
            continue;
        }
        convert_arg(&mut s, f, i, &callee.shown);
        let aname = c_str(&p.name);
        let (ptr, len) = match p.ty {
            Type::String => (format!("v{i}"), format!("v{i}_n")),
            Type::Bytes => (format!("v{i}.buf"), format!("v{i}.len")),
            Type::List { .. } => (format!("v{i}.ptr"), format!("v{i}.len")),
            Type::Record(_) => {
                // `const Point *p` gets the address of the call's own copy.
                let amp = if p.native.contains('*') { "&" } else { "" };
                call_args.push(format!("{amp}v{i}"));
                continue;
            }
            Type::Callback {
                ref params,
                ref result,
            } if !p.callback.is_context() => {
                call_args.push(format!("({})v{i}", bare_fn_type(params, result.as_deref())));
                continue;
            }
            Type::Callback { .. } => {
                call_args.push(format!("aw_cadapt_{}_{i}", c_ident(&callee.shown)));
                call_args.push(format!("&cb{i}"));
                continue;
            }
            ref t => {
                call_args.push(format!("({})v{i}", c_type(t)));
                continue;
            }
        };
        match &p.length {
            None if p.ty == Type::String => {
                // A NUL-terminated C string can't hold a NUL character.
                let _ = writeln!(s, "    if (strlen({ptr}) != (size_t){len}) {{");
                let _ = writeln!(
                    s,
                    "        PyErr_Format(PyExc_ValueError, \"%s() argument '%s' contains a NUL character, which a C string can't hold\", {fname}, {aname});"
                );
                let _ = writeln!(s, "        goto done;\n    }}");
                call_args.push(ptr);
            }
            None => call_args.push(ptr),
            Some(l)
                if l.ty
                    == (Type::Int {
                        signed: false,
                        bits: 64,
                    }) =>
            {
                // A 64-bit unsigned length holds any size Python can have.
                call_args.push(ptr);
                call_args.push(format!("({}){len}", c_type(&l.ty)));
            }
            Some(l) => {
                let _ = writeln!(s, "    if ((unsigned long long){len} > {}) {{", int_max(&l.ty));
                let _ = writeln!(
                    s,
                    "        PyErr_Format(PyExc_OverflowError, \"%s() argument '%s' is too long for its `%s` length\", {fname}, {aname}, {});",
                    c_str(&l.native)
                );
                let _ = writeln!(s, "        goto done;\n    }}");
                call_args.push(ptr);
                call_args.push(format!("({}){len}", c_type(&l.ty)));
            }
        }
    }
    arrays::check_dims(&mut s, f, &callee.shown);
    if f.result_len.is_some() {
        call_args.push("&rn".into());
    }
    same_object_checks(&mut s, f, callee);
    let call = format!("{native}({})", call_args.join(", "));
    let (decl, assign) = match &f.result {
        None => (String::new(), call),
        Some(Type::String) => ("    char *r;\n".to_string(), format!("r = {call}")),
        Some(Type::List { item, .. }) => {
            let len = f
                .result_len
                .as_ref()
                .expect("a returned C array has a length parameter");
            (
                format!("    {} *r;\n    {} rn = 0;\n", c_type(item), c_type(&len.ty)),
                format!("r = {call}"),
            )
        }
        Some(Type::Result { err, .. }) => (format!("    {} r;\n", c_type(err)), format!("r = {call}")),
        Some(Type::Array { item, .. }) => (format!("    {} *r;\n", c_type(item)), format!("r = {call}")),
        Some(Type::Object { .. }) => ("    void *r;\n".to_string(), format!("r = {call}")),
        Some(Type::Option { some }) if matches!(**some, Type::Object { .. }) => {
            ("    void *r;\n".to_string(), format!("r = {call}"))
        }
        // A byte buffer and its length.
        Some(Type::Option { some }) if **some == Type::Bytes => {
            let len = f
                .result_len
                .as_ref()
                .expect("a returned buffer has a length parameter");
            (
                format!("    uint8_t *r;\n    {} rn = 0;\n", c_type(&len.ty)),
                format!("r = {call}"),
            )
        }
        Some(Type::Option { some }) => (format!("    {} *r;\n", c_type(some)), format!("r = {call}")),
        Some(t) => (format!("    {} r;\n", c_type(t)), format!("r = {call}")),
    };
    s.push_str(&decl);
    let crash_name = c_str(&format!("{}.{} ({path}:{})", names.module, callee.shown, f.line));
    match f.gil {
        Gil::Keep => {
            let why = if f.gil_mark.is_some() {
                "antweft: keep-gil"
            } else {
                "numbers only: keep the GIL (the GIL policy)"
            };
            keep_gil_privacy(&mut s, f);
            let _ = writeln!(s, "    aw_set_current({crash_name});");
            let _ = writeln!(s, "    {assign}; /* {why} */");
        }
        Gil::ReleaseAtSize { bytes } => {
            let release = gil_release(&mut s, f, Some(bytes));
            let _ = writeln!(s, "    aw_set_current({crash_name});");
            let _ = writeln!(s, "    AW_CALL({release}, {assign});");
        }
        Gil::Release => {
            let release = gil_release(&mut s, f, None);
            let _ = writeln!(s, "    aw_set_current({crash_name});");
            let _ = writeln!(s, "    AW_CALL({release}, {assign}); /* antweft: release-gil */");
        }
    }
    let _ = writeln!(s, "    aw_set_current(NULL);");
    kept_commit(&mut s, f, &callee.shown);
    let where_ = c_str(&format!("{}.{}", names.module, callee.shown));
    match &f.result {
        None => {
            let _ = writeln!(s, "    result = Py_NewRef(Py_None);");
        }
        Some(Type::Result { .. }) => {
            let _ = writeln!(s, "    if (r != 0) {{");
            let _ = writeln!(
                s,
                "        PyErr_Format(aw_NativeError, \"%s failed with status %d\", {where_}, (int)r);"
            );
            let _ = writeln!(s, "        goto done;\n    }}");
            let _ = writeln!(s, "    result = Py_NewRef(Py_None);");
        }
        Some(Type::String) => {
            let _ = writeln!(
                s,
                "    if (!r) {{\n        result = Py_NewRef(Py_None);\n        goto done;\n    }}"
            );
            let _ = writeln!(
                s,
                "    result = PyUnicode_DecodeUTF8(r, (Py_ssize_t)strlen(r), NULL);"
            );
            if f.frees_result {
                let _ = writeln!(s, "    free(r); /* antweft: owned */");
            }
        }
        Some(t @ Type::List { .. }) => {
            let len = f
                .result_len
                .as_ref()
                .expect("a returned C array has a length parameter");
            if matches!(len.ty, Type::Int { signed: true, .. }) {
                let _ = writeln!(s, "    if (rn < 0) {{");
                let _ = writeln!(
                    s,
                    "        PyErr_Format(aw_NativeError, \"%s returned a negative length (%lld)\", {where_}, (long long)rn);"
                );
                if f.frees_result {
                    let _ = writeln!(s, "        free(r); /* antweft: owned */");
                }
                let _ = writeln!(s, "        goto done;\n    }}");
            }
            let _ = writeln!(s, "    if (!r && rn) {{");
            let _ = writeln!(
                s,
                "        PyErr_Format(aw_NativeError, \"%s returned NULL with a length of %llu\", {where_}, (unsigned long long)rn);"
            );
            let _ = writeln!(s, "        goto done;\n    }}");
            let _ = writeln!(s, "    {{\n        aw_list l = {{(void *)r, (size_t)rn}};");
            let _ = writeln!(s, "        result = aw_out_{}(l);\n    }}", mangle(t));
            if f.frees_result {
                let _ = writeln!(s, "    free(r); /* antweft: owned */");
            }
        }
        Some(Type::Array { .. }) => arrays::c_result(&mut s, f, &where_),
        // A new object: the class's free function releases it later.
        Some(Type::Object { name, .. }) => {
            let _ = writeln!(
                s,
                "    if (!r) {{\n        PyErr_Format(aw_NativeError, \"%s returned NULL\", {where_});\n        goto done;\n    }}"
            );
            let _ = writeln!(
                s,
                "    result = aw_obj_out(r, aw_cls_{name}, {});",
                names.drop_symbol(name)
            );
        }
        Some(Type::Option { some }) if matches!(**some, Type::Object { .. }) => {
            let Type::Object { name, .. } = &**some else {
                unreachable!()
            };
            let _ = writeln!(
                s,
                "    result = r ? aw_obj_out(r, aw_cls_{name}, {}) : Py_NewRef(Py_None);",
                names.drop_symbol(name)
            );
        }
        Some(Type::Option { some }) if **some == Type::Bytes => {
            // Copied into `bytes`, then freed by the library's own destructor (or free() when
            // marked `antweft: owned`); NULL is None.
            let free = match (&f.free_with, f.frees_result) {
                (Some(d), _) => format!("        {d}(r); /* the library's own destructor */\n"),
                (None, true) => "        free(r); /* antweft: owned */\n".to_string(),
                (None, false) => String::new(),
            };
            let _ = writeln!(
                s,
                "    if (!r) {{\n        result = Py_NewRef(Py_None);\n    }} else {{\n        result = PyBytes_FromStringAndSize((const char *)r, (Py_ssize_t)rn);\n{free}    }}"
            );
        }
        Some(Type::Option { some }) => {
            // A returned `Point *`: copied; NULL is None; freed only if `antweft: owned`.
            let _ = writeln!(
                s,
                "    result = r ? aw_out_{}(*r) : Py_NewRef(Py_None);",
                mangle(some)
            );
            if f.frees_result {
                let _ = writeln!(s, "    free(r); /* antweft: owned */");
            }
        }
        Some(t @ Type::Record(_)) => {
            let _ = writeln!(s, "    result = aw_out_{}(r);", mangle(t));
        }
        Some(Type::Enum(e)) => {
            let _ = writeln!(
                s,
                "    result = aw_enum_out(&aw_e_{n}, {where_}, (long long)r);",
                n = e.name
            );
        }
        Some(t) => {
            let _ = writeln!(s, "    result = {};", scalar_to_python(t, "r"));
        }
    }
    // Out-parameters come back after the function's own result: `(rc, meta)`, or just `meta`
    // when it returns nothing or a status.
    let outs: Vec<(usize, &Type)> = f
        .params
        .iter()
        .enumerate()
        .filter(|(_, p)| p.out)
        .map(|(i, p)| (i, &p.ty))
        .collect();
    if !outs.is_empty() {
        let own = !matches!(f.result, None | Some(Type::Result { ok: None, .. }));
        let mut items: Vec<String> = Vec::new();
        if own {
            items.push("result".into());
        }
        for (i, t) in &outs {
            if **t == Type::String {
                // NUL-terminated even if the function filled the whole buffer.
                items.push(format!(
                    "(out{i}[sizeof out{i} - 1] = 0, PyUnicode_DecodeUTF8(out{i}, (Py_ssize_t)strlen(out{i}), \"replace\"))"
                ));
            } else if matches!(t, Type::List { .. }) {
                // As many items as the function says it wrote: its integer result, when it has
                // one (a negative one is an error: none); otherwise the whole array.
                let count = match &f.result {
                    Some(Type::Int { .. }) => format!(
                        "(r < 0 ? (size_t)0 : ((unsigned long long)r > {OUT_ITEMS} ? (size_t){OUT_ITEMS} : (size_t)r))"
                    ),
                    _ => format!("(size_t){OUT_ITEMS}"),
                };
                items.push(format!(
                    "aw_out_{}(((aw_list){{(void *)out{i}, {count}}}))",
                    mangle(t)
                ));
            } else if matches!(t, Type::Int { .. } | Type::Float { .. } | Type::Bool) {
                items.push(scalar_to_python(t, &format!("out{i}")));
            } else {
                items.push(format!("aw_out_{}(out{i})", mangle(t)));
            }
        }
        if items.len() == 1 {
            let _ = writeln!(s, "    Py_XDECREF(result);\n    result = {};", items[0]);
        } else {
            let _ = writeln!(
                s,
                "    {{\n        PyObject *t = PyTuple_New({});\n        if (!t) {{\n            Py_CLEAR(result);\n            goto done;\n        }}",
                items.len()
            );
            for (k, item) in items.iter().enumerate() {
                let take = if item == "result" {
                    "result; result = NULL".to_string()
                } else {
                    item.clone()
                };
                let _ = writeln!(
                    s,
                    "        PyObject *x{k} = {take};\n        if (!x{k}) {{\n            Py_DECREF(t);\n            goto done;\n        }}\n        PyTuple_SET_ITEM(t, {k}, x{k});"
                );
            }
            let _ = writeln!(s, "        result = t;\n    }}");
        }
    }
    let _ = writeln!(s, "done:");
    callback_wins(&mut s, f, &callee.shown);
    for (i, p) in f.params.iter().enumerate() {
        if p.ty == Type::Bytes {
            let _ = writeln!(
                s,
                "    if (o{i}) {{\n        PyMem_Free(v{i}.buf);\n        v{i}.buf = o{i};\n    }}\n    if (v{i}.obj) PyBuffer_Release(&v{i});"
            );
        }
    }
    if arena {
        let _ = writeln!(s, "    aw_release(&ar);");
    }
    let _ = writeln!(s, "    return result;");
    let _ = writeln!(s, "}}");
    s
}

pub(super) fn extern_params(f: &Function) -> String {
    let mut ps: Vec<String> = f
        .params
        .iter()
        .filter(|p| p.shape.is_none())
        .map(|p| match p.ty {
            Type::String | Type::Bytes => "const uint8_t *, size_t".into(),
            // A plain function pointer: the shim casts it to the user's type.
            Type::Callback { .. } if !p.callback.is_context() => "void *".into(),
            ref t => c_type(t),
        })
        .collect();
    if let Some(t) = out_type(f) {
        ps.push(format!("{t} *out"));
    }
    ps.push("aw_error *err".into());
    ps.join(", ")
}

/// The destructor of a raw-pointer type: from Python it closes the
/// object, which frees it once through the class's drop function; `None` does nothing.
pub(super) fn closing_wrapper(f: &Function, class: &str) -> String {
    let fname = c_str(&f.name);
    let pname = c_str(f.params.first().map_or("ptr", |p| p.name.as_str()));
    format!(
        "/* {sig} */\nstatic PyObject *w_{n}(PyObject *self, PyObject *const *args, Py_ssize_t nargs, PyObject *kwnames) {{\n    \
         (void)self;\n    static const char *const names[1] = {{{pname}}};\n    PyObject *argv[1];\n    \
         if (kwnames || nargs != 1) {{\n        if (aw_parse({fname}, args, nargs, kwnames, names, 1, argv) < 0) return NULL;\n        args = argv;\n    }}\n    \
         if (args[0] == Py_None) Py_RETURN_NONE;\n    \
         if (!PyObject_TypeCheck(args[0], (PyTypeObject *)aw_cls_{class})) {{\n        \
         PyErr_Format(PyExc_TypeError, \"%s() argument '%s' must be {class} or None, not %.100s\", {fname}, {pname}, AW_TNAME(Py_TYPE(args[0])));\n        return NULL;\n    }}\n    \
         return aw_obj_close(args[0], NULL);\n}}\n",
        sig = f.python_signature(),
        n = f.name
    )
}
