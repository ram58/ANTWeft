//! Converting values between Python and the boundary types: numbers, text, bytes, lists,
//! options, maps and sets, and the C types each boundary value has.

use super::*;

/// The C type of one list item at the boundary.
pub(super) fn item_c_type(t: &Type) -> String {
    match t {
        Type::String | Type::Bytes => "aw_buf".into(),
        t => c_type(t),
    }
}

/// `(lowest, highest)` of a signed integer type, as C expressions.
pub(super) fn signed_bounds(bits: u8) -> (String, String) {
    if bits == 64 {
        ("LLONG_MIN".to_string(), "LLONG_MAX".to_string())
    } else {
        let hi = (1i128 << (bits - 1)) - 1;
        (format!("({}LL - 1)", -hi), format!("{hi}LL"))
    }
}

pub(super) fn unsigned_max(bits: u8) -> String {
    if bits == 64 {
        "ULLONG_MAX".to_string()
    } else {
        format!("{}ULL", (1u128 << bits) - 1)
    }
}

/// `static int aw_in_<list>(...)`: copies a Python sequence into a native array, recursively.
/// The fast path handles exact `int`/`float`/`str`; anything else goes through the same checks
/// as a plain argument, with the item's path in the message.
pub(super) fn in_converter(t: &Type) -> String {
    let item = match t {
        Type::List { item, .. } => item,
        Type::Option { some } => return opt_in_converter(t, some),
        Type::Record(r) => return rec_in_converter(t, r),
        Type::Map { key, value } => return map_in_converter(t, key, value),
        Type::Set { item } => return set_in_converter(t, item),
        Type::Enum(e) => {
            return format!(
                "\n/* {n} from Python. */\nstatic int aw_in_{m}(PyObject *o, const char *fn, const char *path, aw_arena *a, aw_enum_{n} *out) {{\n    \
                 (void)a;\n    long long v;\n    if (aw_enum_in(o, &aw_e_{n}, fn, path, &v) < 0) return -1;\n    *out = (aw_enum_{n})v;\n    return 0;\n}}\n",
                n = e.name,
                m = mangle(t),
            );
        }
        other => unreachable!("no converter for {other:?}"),
    };
    let m = mangle(t);
    let cty = item_c_type(item);
    let what = c_str(&format!("a list of {}", item.python()));
    let slow = |call: String| {
        format!(
            "            char p[256];\n            AW_ITEM_PATH(p, path, i);\n            if ({call} < 0) return -1;\n"
        )
    };
    let body = match &**item {
        Type::Float { .. } => format!(
            "        if (PyFloat_CheckExact(it)) {{\n            arr[i] = ({cty})PyFloat_AS_DOUBLE(it);\n        }} else {{\n            double v;\n{}            arr[i] = ({cty})v;\n        }}\n",
            slow("aw_float(it, fn, p, &v)".into())
        ),
        Type::Int { signed: true, bits } => {
            let (lo, hi) = signed_bounds(*bits);
            format!(
                "        int of = 0;\n        long long v = PyLong_CheckExact(it) ? PyLong_AsLongLongAndOverflow(it, &of) : 0;\n        \
                 if (!PyLong_CheckExact(it) || of || v < {lo} || v > {hi} || (v == -1 && PyErr_Occurred())) {{\n            PyErr_Clear();\n{}        }}\n        arr[i] = ({cty})v;\n",
                slow(format!("aw_signed(it, fn, p, \"{}\", {lo}, {hi}, &v)", rust_name(item)))
            )
        }
        Type::Int { signed: false, bits } => {
            let hi = unsigned_max(*bits);
            format!(
                "        unsigned long long v = 0;\n        \
                 if (!PyLong_CheckExact(it) || ((v = PyLong_AsUnsignedLongLong(it)) == (unsigned long long)-1 && PyErr_Occurred()) || v > {hi}) {{\n            PyErr_Clear();\n{}        }}\n        arr[i] = ({cty})v;\n",
                slow(format!("aw_unsigned(it, fn, p, \"{}\", {hi}, &v)", rust_name(item)))
            )
        }
        Type::Bool => format!(
            "        if (it == Py_True) {{\n            arr[i] = true;\n        }} else if (it == Py_False) {{\n            arr[i] = false;\n        }} else {{\n            bool v;\n{}            arr[i] = v;\n        }}\n",
            slow("aw_bool(it, fn, p, &v)".into())
        ),
        // With the GIL released, another thread could replace an item of the caller's own list
        // and free its text: hold each item then. Tuples and copies can't change.
        Type::String => format!(
            "        const char *t = NULL;\n        Py_ssize_t tn = 0;\n        if (PyUnicode_Check(it)) {{\n            t = PyUnicode_AsUTF8AndSize(it, &tn);\n            if (!t) return -1;\n        }} else {{\n{}        }}\n        \
             if (s == o && aw_hold(a, 1, Py_NewRef(it)) < 0) {{\n            Py_DECREF(it);\n            return -1;\n        }}\n        \
             arr[i].ptr = (uint8_t *)t;\n        arr[i].len = (size_t)tn;\n        arr[i].owned = false;\n        a->bytes += (size_t)tn;\n",
            slow("aw_str(it, fn, p, &t, &tn)".into())
        ),
        Type::Bytes => "        char p[256];\n        AW_ITEM_PATH(p, path, i);\n        if (aw_buf_in(it, fn, p, a, &arr[i]) < 0) return -1;\n".to_string(),
        inner @ (Type::List { .. } | Type::Option { .. } | Type::Enum(_) | Type::Record(_) | Type::Map { .. } | Type::Set { .. }) => format!(
            "        char p[256];\n        AW_ITEM_PATH(p, path, i);\n        if (aw_in_{}(it, fn, p, a, &arr[i]) < 0) return -1;\n",
            mangle(inner)
        ),
        other => unreachable!("not a list item built in this version: {other:?}"),
    };
    // Step 4: numbers also come zero-copy from a buffer of exactly their type. `bool` doesn't: a
    // buffer of `?` could hold bytes other than 0 and 1, which Rust's `bool` can't.
    let buffer = match &**item {
        Type::Int { signed, bits } => format!(
            "    int b = aw_numbuf(o, fn, path, '{}', {}, a, out);\n    if (b) return b < 0 ? -1 : 0;\n",
            if *signed { 'i' } else { 'u' },
            bits / 8
        ),
        Type::Float { bits } => format!(
            "    int b = aw_numbuf(o, fn, path, 'f', {}, a, out);\n    if (b) return b < 0 ? -1 : 0;\n",
            bits / 8
        ),
        _ => String::new(),
    };
    format!(
        "\n/* {py} from Python. */\nstatic int aw_in_{m}(PyObject *o, const char *fn, const char *path, aw_arena *a, aw_list *out) {{\n{buffer}    \
         PyObject *s = aw_seq(o, fn, path, {what}, a);\n    if (!s) return -1;\n    Py_ssize_t n = AW_SEQ_SIZE(s);\n    PyObject **items = aw_seq_items(s, a);\n    if (n && !items) return -1; /* an empty list may have no item array */\n    \
         {cty} *arr = aw_alloc_n(a, (size_t)n, sizeof({cty}));\n    if (!arr) return -1;\n    for (Py_ssize_t i = 0; i < n; i++) {{\n        PyObject *it = items[i];\n{body}    }}\n    \
         a->bytes += sizeof({cty}) * (size_t)n;\n    out->ptr = arr;\n    out->len = (size_t)n;\n    return 0;\n}}\n",
        py = t.python(),
    )
}

/// `static PyObject *aw_out_<list>(aw_list)`: builds a Python list from a native array. It
/// doesn't free the array; the caller does, with the allocator that made it.
pub(super) fn out_converter(t: &Type) -> String {
    let item = match t {
        Type::List { item, .. } => item,
        Type::Option { some } => {
            return format!(
                "\n/* {py} to Python. */\nstatic PyObject *aw_out_{m}({cty} v) {{\n    if (!v.some) return Py_NewRef(Py_None);\n    return {};\n}}\n",
                value_to_python(some, "v.value"),
                py = t.python(),
                m = mangle(t),
                cty = c_type(t),
            );
        }
        Type::Enum(e) => {
            return format!(
                "\n/* {n} to Python. */\nstatic PyObject *aw_out_{m}(aw_enum_{n} v) {{\n    return aw_enum_out(&aw_e_{n}, NULL, (long long)v);\n}}\n",
                n = e.name,
                m = mangle(t),
            );
        }
        Type::Record(r) => return rec_out_converter(t, r),
        Type::Map { key, value } => return map_out_converter(t, key, value),
        Type::Set { item } => return set_out_converter(t, item),
        other => unreachable!("no converter for {other:?}"),
    };
    let m = mangle(t);
    let cty = item_c_type(item);
    let expr = value_to_python(item, "v[i]");
    format!(
        "\n/* {py} to Python. */\nstatic PyObject *aw_out_{m}(aw_list l) {{\n    PyObject *r = PyList_New((Py_ssize_t)l.len);\n    if (!r) return NULL;\n    \
         const {cty} *v = (const {cty} *)l.ptr;\n    for (size_t i = 0; i < l.len; i++) {{\n        PyObject *x = {expr};\n        if (!x) {{\n            Py_DECREF(r);\n            return NULL;\n        }}\n        \
         PyList_SET_ITEM(r, (Py_ssize_t)i, x);\n    }}\n    return r;\n}}\n",
        py = t.python(),
    )
}

/// A C expression turning the boundary value `var` of type `t` into a new Python object.
pub(super) fn value_to_python(t: &Type, var: &str) -> String {
    match t {
        Type::String => format!("aw_text({var})"),
        Type::Bytes => format!("PyBytes_FromStringAndSize((const char *){var}.ptr, (Py_ssize_t){var}.len)"),
        inner @ (Type::List { .. }
        | Type::Option { .. }
        | Type::Enum(_)
        | Type::Record(_)
        | Type::Map { .. }
        | Type::Set { .. }) => {
            format!("aw_out_{}({var})", mangle(inner))
        }
        scalar => scalar_to_python(scalar, var),
    }
}

/// `static int aw_in_map_<K>_<V>(...)`: a `dict`, as its keys and its values, each converted
/// like a list, so errors read `d.keys()[2]` / `d.values()[1]`.
pub(super) fn map_in_converter(t: &Type, key: &Type, value: &Type) -> String {
    let list = |x: &Type| {
        mangle(&Type::List {
            item: Box::new(x.clone()),
            borrowed: false,
        })
    };
    format!(
        "\n/* {py} from Python. */\nstatic int aw_in_{m}(PyObject *o, const char *fn, const char *path, aw_arena *a, aw_map *out) {{\n    \
         if (!PyDict_Check(o)) {{\n        PyErr_Format(PyExc_TypeError, \"%s() argument '%s' must be dict, not %.100s\", fn, path, AW_TNAME(Py_TYPE(o)));\n        return -1;\n    }}\n    \
         PyObject *k, *v;\n    if (aw_dict_split(o, a, &k, &v) < 0) return -1;\n    \
         char p[256];\n    snprintf(p, sizeof p, \"%s.keys()\", path);\n    if (aw_in_{lk}(k, fn, p, a, &out->keys) < 0) return -1;\n    \
         snprintf(p, sizeof p, \"%s.values()\", path);\n    return aw_in_{lv}(v, fn, p, a, &out->values);\n}}\n",
        py = t.python(),
        m = mangle(t),
        lk = list(key),
        lv = list(value),
    )
}

/// `static int aw_in_set_<T>(...)`: a `set` or `frozenset`, converted like a list.
pub(super) fn set_in_converter(t: &Type, item: &Type) -> String {
    let list = mangle(&Type::List {
        item: Box::new(item.clone()),
        borrowed: false,
    });
    format!(
        "\n/* {py} from Python. */\nstatic int aw_in_{m}(PyObject *o, const char *fn, const char *path, aw_arena *a, aw_list *out) {{\n    \
         if (!PySet_Check(o) && !PyFrozenSet_Check(o)) {{\n        PyErr_Format(PyExc_TypeError, \"%s() argument '%s' must be set or frozenset, not %.100s\", fn, path, AW_TNAME(Py_TYPE(o)));\n        return -1;\n    }}\n    \
         PyObject *l = PySequence_List(o);\n    if (!l) return -1;\n    if (aw_hold(a, 1, l) < 0) {{\n        Py_DECREF(l);\n        return -1;\n    }}\n    \
         return aw_in_{list}(l, fn, path, a, out);\n}}\n",
        py = t.python(),
        m = mangle(t),
    )
}

/// `static PyObject *aw_out_map_<K>_<V>(...)`: a new `dict` from the two lists.
pub(super) fn map_out_converter(t: &Type, key: &Type, value: &Type) -> String {
    let list = |x: &Type| {
        mangle(&Type::List {
            item: Box::new(x.clone()),
            borrowed: false,
        })
    };
    format!(
        "\n/* {py} to Python. */\nstatic PyObject *aw_out_{m}(aw_map v) {{\n    PyObject *ks = aw_out_{lk}(v.keys);\n    if (!ks) return NULL;\n    \
         PyObject *vs = aw_out_{lv}(v.values);\n    PyObject *d = vs ? PyDict_New() : NULL;\n    \
         for (Py_ssize_t i = 0; d && i < PyList_GET_SIZE(ks); i++) {{\n        if (PyDict_SetItem(d, PyList_GET_ITEM(ks, i), PyList_GET_ITEM(vs, i)) < 0) Py_CLEAR(d);\n    }}\n    \
         Py_DECREF(ks);\n    Py_XDECREF(vs);\n    return d;\n}}\n",
        py = t.python(),
        m = mangle(t),
        lk = list(key),
        lv = list(value),
    )
}

/// `static PyObject *aw_out_set_<T>(...)`: a new `set` from the list.
pub(super) fn set_out_converter(t: &Type, item: &Type) -> String {
    let list = mangle(&Type::List {
        item: Box::new(item.clone()),
        borrowed: false,
    });
    format!(
        "\n/* {py} to Python. */\nstatic PyObject *aw_out_{m}(aw_list v) {{\n    PyObject *l = aw_out_{list}(v);\n    if (!l) return NULL;\n    \
         PyObject *r = PySet_New(l);\n    Py_DECREF(l);\n    return r;\n}}\n",
        py = t.python(),
        m = mangle(t),
    )
}

/// `static int aw_in_opt_<T>(...)`: `None`, or a value converted exactly as `T`.
pub(super) fn opt_in_converter(t: &Type, some: &Type) -> String {
    let cty = c_type(some);
    let conv = match some {
        Type::Float { .. } => {
            format!(
                "    double v;\n    if (aw_float(o, fn, path, &v) < 0) return -1;\n    out->value = ({cty})v;\n"
            )
        }
        Type::Int { signed: true, bits } => {
            let (lo, hi) = signed_bounds(*bits);
            format!(
                "    long long v;\n    if (aw_signed(o, fn, path, \"{}\", {lo}, {hi}, &v) < 0) return -1;\n    out->value = ({cty})v;\n",
                rust_name(some)
            )
        }
        Type::Int { signed: false, bits } => format!(
            "    unsigned long long v;\n    if (aw_unsigned(o, fn, path, \"{}\", {}, &v) < 0) return -1;\n    out->value = ({cty})v;\n",
            rust_name(some),
            unsigned_max(*bits)
        ),
        Type::Bool => {
            "    bool v;\n    if (aw_bool(o, fn, path, &v) < 0) return -1;\n    out->value = v;\n".to_string()
        }
        Type::String => "    if (aw_str_held(o, fn, path, a, &out->value) < 0) return -1;\n".to_string(),
        Type::Bytes => "    if (aw_buf_in(o, fn, path, a, &out->value) < 0) return -1;\n".to_string(),
        inner @ (Type::List { .. }
        | Type::Option { .. }
        | Type::Enum(_)
        | Type::Record(_)
        | Type::Map { .. }
        | Type::Set { .. }) => {
            format!(
                "    if (aw_in_{}(o, fn, path, a, &out->value) < 0) return -1;\n",
                mangle(inner)
            )
        }
        other => unreachable!("not an option item built in this version: {other:?}"),
    };
    format!(
        "\n/* {py} from Python. */\nstatic int aw_in_{m}(PyObject *o, const char *fn, const char *path, aw_arena *a, {opt} *out) {{\n    \
         if (o == Py_None) {{\n        out->some = false;\n        return 0;\n    }}\n    out->some = true;\n{conv}    return 0;\n}}\n",
        py = t.python(),
        m = mangle(t),
        opt = c_type(t),
    )
}

/// The C types and per-module objects behind enums and options, inner types first. An enum is
/// `int64_t` from Rust, and from C a mirror `enum` with the same values, so the compiler gives
/// it exactly the size and signedness of the user's own enum.
pub(super) fn type_decls(types: &[Type], lang: Lang, module: &str) -> String {
    let mut s = String::new();
    for t in types {
        match t {
            Type::Enum(e) => {
                let n = &e.name;
                match lang {
                    Lang::Rust | Lang::Go => {
                        let _ = writeln!(s, "\ntypedef int64_t aw_enum_{n};");
                    }
                    Lang::C => {
                        let vs: Vec<String> = e
                            .variants
                            .iter()
                            .map(|v| format!("aw_{n}_{} = {}", v.name, c_ll(v.value)))
                            .collect();
                        let _ = writeln!(s, "\ntypedef enum {{ {} }} aw_enum_{n};", vs.join(", "));
                    }
                }
                // A table of members by value when the values span at most 256 (no dict lookup).
                let lo = e.variants.iter().map(|v| v.value).min().unwrap_or(0);
                let hi = e.variants.iter().map(|v| v.value).max().unwrap_or(0);
                let span = (hi as i128 - lo as i128 + 1) as u128;
                let table = if span <= 256 {
                    let _ = writeln!(s, "static PyObject *aw_tab_{n}[{span}];");
                    format!("aw_tab_{n}")
                } else {
                    "NULL".into()
                };
                let _ = writeln!(
                    s,
                    "static aw_enum aw_e_{n} = {{{}, NULL, NULL, {table}, {}, {}}};",
                    c_str(n),
                    c_ll(lo),
                    if span <= 256 { span } else { 0 }
                );
            }
            Type::Option { some } => {
                let _ = writeln!(
                    s,
                    "\ntypedef struct {{\n    bool some;\n    {} value;\n}} {};",
                    c_type(some),
                    c_type(t)
                );
            }
            Type::Record(r) => s.push_str(&record_type(r, module)),
            _ => {}
        }
    }
    s
}

/// Is field type `t` stored inline in the record's Python object (numbers and `bool`), rather
/// than as a Python object?
pub(super) fn inline(t: &Type) -> bool {
    matches!(t, Type::Int { .. } | Type::Float { .. } | Type::Bool)
}

/// C statements converting the Python number `obj` into `dst`, returning -1 on error (a union's
/// number member going in).
pub(super) fn number_in(ty: &Type, obj: &str, fname: &str, path: &str, dst: &str) -> String {
    let cty = c_type(ty);
    let (decl, call) = match ty {
        Type::Float { .. } => (
            "double v".to_string(),
            format!("aw_float({obj}, {fname}, {path}, &v)"),
        ),
        Type::Bool => (
            "bool v".to_string(),
            format!("aw_bool({obj}, {fname}, {path}, &v)"),
        ),
        Type::Int { signed: true, bits } => {
            let (lo, hi) = signed_bounds(*bits);
            (
                "long long v".to_string(),
                format!(
                    "aw_signed({obj}, {fname}, {path}, \"{}\", {lo}, {hi}, &v)",
                    rust_name(ty)
                ),
            )
        }
        Type::Int { signed: false, bits } => (
            "unsigned long long v".to_string(),
            format!(
                "aw_unsigned({obj}, {fname}, {path}, \"{}\", {}, &v)",
                rust_name(ty),
                unsigned_max(*bits)
            ),
        ),
        other => unreachable!("not a number: {other:?}"),
    };
    format!(
        "    {{\n        {decl};\n        if ({call} < 0) return -1;\n        {dst} = ({cty})v;\n    }}\n"
    )
}

/// The converters a module's functions need: `in` for parameters, `out` for results. A C
/// function returning `Point *` is read through the pointer, so it needs `Point`'s converter,
/// not the option's.
pub(super) fn converters(functions: &[&Function], lang: Lang) -> (Vec<Type>, Vec<Type>) {
    let (mut ins, mut outs) = (Vec::new(), Vec::new());
    for f in functions {
        for p in &f.params {
            // A callback's arguments go native -> Python; its result Python -> native.
            if let Type::Callback { params, result } = &p.ty {
                for (t, _) in params {
                    compound_types(t, &mut outs);
                }
                if let Some(r) = result {
                    compound_types(r, &mut ins);
                }
                continue;
            }
            // An out-parameter goes native -> Python.
            if p.out {
                compound_types(&p.ty, &mut outs);
                continue;
            }
            compound_types(&p.ty, &mut ins);
        }
        match &f.result {
            Some(Type::Option { some }) if lang == Lang::C => compound_types(some, &mut outs),
            Some(r) => compound_types(r, &mut outs),
            None => {}
        }
    }
    (ins, outs)
}

/// The C type of a value at the boundary.
pub(super) fn c_type(t: &Type) -> String {
    match t {
        // Objects (and optional ones, NULL for None) cross as opaque handles.
        Type::Object { .. } => "void *".into(),
        Type::Option { some } if matches!(**some, Type::Object { .. }) => "void *".into(),
        Type::Bool => "bool".into(),
        Type::Int { signed, bits } => format!("{}int{bits}_t", if *signed { "" } else { "u" }),
        Type::Float { bits: 32 } => "float".into(),
        Type::Float { .. } => "double".into(),
        Type::String | Type::Bytes => "aw_buf".into(),
        Type::Result { ok, .. } => ok.as_deref().map_or("void".into(), c_type),
        Type::List { .. } => "aw_list".into(),
        t @ Type::Option { .. } => format!("aw_{}", mangle(t)),
        Type::Enum(e) => format!("aw_enum_{}", e.name),
        Type::Record(r) => format!("aw_rec_{}", r.name),
        Type::Map { .. } => "aw_map".into(),
        Type::Set { .. } => "aw_list".into(),
        Type::Callback { .. } => "aw_callback".into(),
        Type::Array { .. } => "aw_array".into(),
    }
}

/// The Rust name, used in messages so they match the user's own code.
pub(super) fn rust_name(t: &Type) -> String {
    match t {
        Type::Int { signed, bits } => format!("{}{bits}", if *signed { "i" } else { "u" }),
        Type::Float { bits } => format!("f{bits}"),
        Type::Bool => "bool".into(),
        other => other.python(),
    }
}

/// C: the expression turning a returned scalar `var` into a Python object.
pub(super) fn scalar_to_python(t: &Type, var: &str) -> String {
    match t {
        Type::Bool => format!("PyBool_FromLong({var})"),
        Type::Int { signed: true, .. } => format!("PyLong_FromLongLong((long long){var})"),
        Type::Int { signed: false, .. } => format!("PyLong_FromUnsignedLongLong((unsigned long long){var})"),
        Type::Float { .. } => format!("PyFloat_FromDouble((double){var})"),
        other => unreachable!("not a scalar: {other:?}"),
    }
}

/// The largest value of an integer type, as a C expression.
pub(super) fn int_max(t: &Type) -> String {
    match t {
        Type::Int { signed: true, bits } => format!("{}ULL", (1u128 << (bits - 1)) - 1),
        Type::Int {
            signed: false,
            bits: 64,
        } => "ULLONG_MAX".into(),
        Type::Int { signed: false, bits } => format!("{}ULL", (1u128 << bits) - 1),
        other => unreachable!("not an integer: {other:?}"),
    }
}

/// A `long long` literal. `-9223372036854775808LL` isn't one in C (the minus applies to a
/// literal that doesn't fit), so the smallest value is spelt as an expression.
pub(super) fn c_ll(v: i64) -> String {
    if v == i64::MIN {
        "(-9223372036854775807LL - 1)".into()
    } else {
        format!("{v}LL")
    }
}
