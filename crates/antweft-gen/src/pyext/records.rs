//! Records (frozen dataclasses over a C base), unions, and enums: their C types, converters and
//! module-init code.

use super::*;

/// A record field kept as a C number in the Python object. A union's fields never are: each
/// may be `None`.
pub(super) fn stored_inline(r: &antweft_core::Record, f: &antweft_core::Field) -> bool {
    !r.union && f.len.is_none() && inline(&f.ty)
}

/// A record's boundary struct, its Python object struct, and the C base type behind its
/// dataclass (S1's hybrid, decision 2): numbers inline, other fields as Python objects.
pub(super) fn record_type(r: &antweft_core::Record, module: &str) -> String {
    let n = &r.name;
    let objects: Vec<&antweft_core::Field> = r.fields.iter().filter(|f| !stored_inline(r, f)).collect();
    let gc = !objects.is_empty();
    let mut s = String::new();
    // The boundary struct: the user's own layout from C, the shim's `#[repr(C)]` mirror from Rust.
    let _ = writeln!(s, "\ntypedef {} {{", if r.union { "union" } else { "struct" });
    for f in &r.fields {
        match (f.len, &f.ty) {
            // A C fixed-size array field, inline as in the user's struct.
            (Some(n), Type::List { item, .. }) => {
                let _ = writeln!(s, "    {} f_{}[{n}];", item_c_type(item), f.name);
            }
            // A fixed-size array of two or more dimensions, inline as in the user's struct.
            (None, Type::Array { item, .. }) if !f.shape.is_empty() => {
                let dims: String = f.shape.iter().map(|d| format!("[{d}]")).collect();
                let _ = writeln!(s, "    {} f_{}{dims};", item_c_type(item), f.name);
            }
            _ => {
                let _ = writeln!(s, "    {} f_{};", c_type(&f.ty), f.name);
            }
        }
    }
    let _ = writeln!(s, "}} aw_rec_{n};");
    let _ = writeln!(s, "typedef struct {{\n    PyObject_HEAD\n    PyObject *weak;");
    if r.union {
        // The bytes a union came from C with, so it goes back exactly as it came.
        let _ = writeln!(s, "    int has_raw;\n    aw_rec_{n} raw;");
    }
    for f in &r.fields {
        let decl = if stored_inline(r, f) {
            format!("{} f_{}", c_type(&f.ty), f.name)
        } else {
            format!("PyObject *f_{}", f.name)
        };
        let _ = writeln!(s, "    {decl};");
    }
    let _ = writeln!(s, "}} aw_obj_{n};");
    let _ = writeln!(
        s,
        "static PyObject *aw_cls_{n}; /* the dataclass */\nstatic PyTypeObject *aw_base_{n}; /* its C base */"
    );
    let fname = c_str(n);
    for f in &r.fields {
        let fl = &f.name;
        let field = format!("((aw_obj_{n} *)self)->f_{fl}");
        let aname = c_str(fl);
        if r.union {
            // Unset is `None`; setting a member forgets the bytes from C.
            let _ = write!(
                s,
                "static PyObject *aw_get_{n}_{fl}(PyObject *self, void *c) {{\n    (void)c;\n    \
                 return Py_NewRef({field} ? {field} : Py_None);\n}}\n\
                 static int aw_set_{n}_{fl}(PyObject *self, PyObject *x, void *c) {{\n    (void)c;\n    \
                 if (!x) {{\n        PyErr_SetString(PyExc_AttributeError, \"can't delete a record field\");\n        return -1;\n    }}\n    \
                 ((aw_obj_{n} *)self)->has_raw = 0;\n    Py_XSETREF({field}, Py_NewRef(x));\n    return 0;\n}}\n"
            );
            continue;
        }
        if inline(&f.ty) {
            let cty = c_type(&f.ty);
            let (decl, call) = match &f.ty {
                Type::Float { .. } => ("double v", format!("aw_float(x, {fname}, {aname}, &v)")),
                Type::Bool => ("bool v", format!("aw_bool(x, {fname}, {aname}, &v)")),
                Type::Int { signed: true, bits } => {
                    let (lo, hi) = signed_bounds(*bits);
                    (
                        "long long v",
                        format!(
                            "aw_signed(x, {fname}, {aname}, \"{}\", {lo}, {hi}, &v)",
                            rust_name(&f.ty)
                        ),
                    )
                }
                Type::Int { signed: false, bits } => (
                    "unsigned long long v",
                    format!(
                        "aw_unsigned(x, {fname}, {aname}, \"{}\", {}, &v)",
                        rust_name(&f.ty),
                        unsigned_max(*bits)
                    ),
                ),
                other => unreachable!("not inline: {other:?}"),
            };
            let _ = write!(
                s,
                "static PyObject *aw_get_{n}_{fl}(PyObject *self, void *c) {{\n    (void)c;\n    return {};\n}}\n\
                 static int aw_set_{n}_{fl}(PyObject *self, PyObject *x, void *c) {{\n    (void)c;\n    \
                 if (!x) {{\n        PyErr_SetString(PyExc_AttributeError, \"can't delete a record field\");\n        return -1;\n    }}\n    \
                 {decl};\n    if ({call} < 0) return -1;\n    {field} = ({cty})v;\n    return 0;\n}}\n",
                scalar_to_python(&f.ty, &field)
            );
        } else {
            let _ = write!(
                s,
                "static PyObject *aw_get_{n}_{fl}(PyObject *self, void *c) {{\n    (void)c;\n    \
                 if (!{field}) {{\n        PyErr_SetString(PyExc_AttributeError, {aname});\n        return NULL;\n    }}\n    return Py_NewRef({field});\n}}\n\
                 static int aw_set_{n}_{fl}(PyObject *self, PyObject *x, void *c) {{\n    (void)c;\n    \
                 if (!x) {{\n        PyErr_SetString(PyExc_AttributeError, \"can't delete a record field\");\n        return -1;\n    }}\n    \
                 Py_XSETREF({field}, Py_NewRef(x));\n    return 0;\n}}\n"
            );
        }
    }
    if gc {
        let _ = writeln!(
            s,
            "static int aw_traverse_{n}(PyObject *self, visitproc visit, void *arg) {{"
        );
        for f in &objects {
            let _ = writeln!(s, "    Py_VISIT(((aw_obj_{n} *)self)->f_{});", f.name);
        }
        let _ = writeln!(s, "    Py_VISIT(Py_TYPE(self));\n    return 0;\n}}");
        let _ = writeln!(s, "static int aw_clear_{n}(PyObject *self) {{");
        for f in &objects {
            let _ = writeln!(s, "    Py_CLEAR(((aw_obj_{n} *)self)->f_{});", f.name);
        }
        let _ = writeln!(s, "    return 0;\n}}");
    }
    let _ = writeln!(
        s,
        "static void aw_dealloc_{n}(PyObject *self) {{\n    PyTypeObject *tp = Py_TYPE(self);"
    );
    if gc {
        let _ = writeln!(s, "    PyObject_GC_UnTrack(self);");
    }
    let _ = writeln!(
        s,
        "    if (((aw_obj_{n} *)self)->weak) PyObject_ClearWeakRefs(self);"
    );
    if gc {
        let _ = writeln!(s, "    aw_clear_{n}(self);");
    }
    let _ = writeln!(
        s,
        "    ((freefunc)PyType_GetSlot(tp, Py_tp_free))(self);\n    Py_DECREF(tp);\n}}"
    );
    let _ = writeln!(s, "static PyGetSetDef aw_getset_{n}[] = {{");
    for f in &r.fields {
        let _ = writeln!(
            s,
            "    {{{}, aw_get_{n}_{fl}, aw_set_{n}_{fl}, NULL, NULL}},",
            c_str(&f.name),
            fl = f.name
        );
    }
    let _ = writeln!(s, "    {{NULL, NULL, NULL, NULL, NULL}},\n}};");
    let _ = writeln!(
        s,
        "static PyMemberDef aw_members_{n}[] = {{\n    {{\"__weaklistoffset__\", Py_T_PYSSIZET, offsetof(aw_obj_{n}, weak), Py_READONLY, NULL}},\n    {{NULL, 0, 0, 0, NULL}},\n}};"
    );
    let gc_slots = if gc {
        format!("{{Py_tp_traverse, aw_traverse_{n}}}, {{Py_tp_clear, aw_clear_{n}}}, ")
    } else {
        String::new()
    };
    let _ = writeln!(
        s,
        "static PyType_Slot aw_slots_{n}[] = {{{{Py_tp_dealloc, aw_dealloc_{n}}}, {{Py_tp_getset, aw_getset_{n}}}, {{Py_tp_members, aw_members_{n}}}, {gc_slots}{{0, NULL}}}};"
    );
    let _ = writeln!(
        s,
        "static PyType_Spec aw_spec_{n} = {{{}, sizeof(aw_obj_{n}), 0, Py_TPFLAGS_DEFAULT | Py_TPFLAGS_BASETYPE{}, aw_slots_{n}}};",
        c_str(&format!("{module}._{n}Base")),
        if gc { " | Py_TPFLAGS_HAVE_GC" } else { "" }
    );
    s
}

/// C statements copying array field `f` from the Python object `src` into `out->f_<name>`:
/// exactly its item type and shape (`p` names it in messages; `a` is the arena).
fn array_field_in(f: &antweft_core::Field, src: &str) -> String {
    let Type::Array { item, .. } = &f.ty else {
        unreachable!("an array field")
    };
    let (k, size) = super::arrays::kind(item);
    let fl = &f.name;
    let mut checks = String::new();
    for (axis, d) in f.shape.iter().enumerate() {
        let _ = writeln!(
            checks,
            "        if (aw_dim_fixed(&x, {axis}, {d}, fn, p) < 0) return -1;"
        );
    }
    format!(
        "    {{\n        aw_array x;\n        if (aw_array_in({src}, fn, p, '{k}', {size}, {}, 0, a, &x) < 0) return -1;\n{checks}        \
         memcpy(out->f_{fl}, x.ptr, sizeof out->f_{fl});\n    }}\n",
        f.shape.len()
    )
}

/// A C expression making a NumPy array (a copy) of array field `f` of the boundary struct `v`.
fn array_field_out(f: &antweft_core::Field, v: &str, record: &str) -> String {
    let Type::Array { item, .. } = &f.ty else {
        unreachable!("an array field")
    };
    let (k, size) = super::arrays::kind(item);
    let shape: Vec<String> = f.shape.iter().map(|d| format!("{d}")).collect();
    format!(
        "aw_array_out(&(aw_array){{.ptr = (void *){v}.f_{fl}, .ndim = {}, .shape = {{{}}}}}, '{k}', {size}, NULL, {})",
        f.shape.len(),
        shape.join(", "),
        c_str(&format!("{record}.{}", f.name)),
        fl = f.name,
    )
}

/// Whether `f` is a fixed-size array of two or more dimensions (a NumPy array in Python).
pub(super) fn is_array_field(f: &antweft_core::Field) -> bool {
    !f.shape.is_empty() && matches!(f.ty, Type::Array { .. })
}

/// `static int aw_in_rec_<R>(...)`: copies a record's fields into its boundary struct. Inline
/// numbers copy directly; other fields convert like any value, with `path.field` in messages.
pub(super) fn rec_in_converter(t: &Type, r: &antweft_core::Record) -> String {
    if r.union {
        return union_in_converter(t, r);
    }
    let n = &r.name;
    let mut body = String::new();
    for f in &r.fields {
        let fl = &f.name;
        if is_array_field(f) {
            let _ = write!(
                body,
                "    snprintf(p, sizeof p, \"%s.%s\", path, {q});\n    \
                 if (!r->f_{fl}) {{\n        PyErr_Format(PyExc_TypeError, \"%s() argument '%s' isn't set\", fn, p);\n        return -1;\n    }}\n{}",
                array_field_in(f, &format!("r->f_{fl}")),
                q = c_str(fl),
            );
            continue;
        }
        if inline(&f.ty) {
            let _ = writeln!(body, "    out->f_{fl} = r->f_{fl};");
            continue;
        }
        if let Some(n) = f.len {
            // Exactly `n` items, copied into the struct's own array.
            let _ = write!(
                body,
                "    snprintf(p, sizeof p, \"%s.%s\", path, {q});\n    \
                 if (!r->f_{fl}) {{\n        PyErr_Format(PyExc_TypeError, \"%s() argument '%s' isn't set\", fn, p);\n        return -1;\n    }}\n    \
                 {{\n        aw_list l;\n        if (aw_in_{m}(r->f_{fl}, fn, p, a, &l) < 0) return -1;\n        \
                 if (l.len != {n}) {{\n            PyErr_Format(PyExc_TypeError, \"%s() argument '%s' must have {n} items, not %zu\", fn, p, l.len);\n            return -1;\n        }}\n        \
                 memcpy(out->f_{fl}, l.ptr, sizeof out->f_{fl});\n    }}\n",
                q = c_str(fl),
                m = mangle(&f.ty),
            );
            continue;
        }
        let call = match &f.ty {
            Type::String => format!("aw_str_held(r->f_{fl}, fn, p, a, &out->f_{fl})"),
            Type::Bytes => format!("aw_buf_in(r->f_{fl}, fn, p, a, &out->f_{fl})"),
            inner => format!("aw_in_{}(r->f_{fl}, fn, p, a, &out->f_{fl})", mangle(inner)),
        };
        let _ = write!(
            body,
            "    snprintf(p, sizeof p, \"%s.%s\", path, {q});\n    \
             if (!r->f_{fl}) {{\n        PyErr_Format(PyExc_TypeError, \"%s() argument '%s' isn't set\", fn, p);\n        return -1;\n    }}\n    \
             if ({call} < 0) return -1;\n",
            q = c_str(fl)
        );
    }
    let p = if r.fields.iter().all(|f| inline(&f.ty)) {
        "    (void)a;\n"
    } else {
        "    char p[256];\n"
    };
    format!(
        "\n/* {n} from Python. */\nstatic int aw_in_{m}(PyObject *o, const char *fn, const char *path, aw_arena *a, aw_rec_{n} *out) {{\n{p}    \
         if (!PyObject_TypeCheck(o, aw_base_{n})) {{\n        PyErr_Format(PyExc_TypeError, \"%s() argument '%s' must be {n}, not %.100s\", fn, path, AW_TNAME(Py_TYPE(o)));\n        return -1;\n    }}\n    \
         aw_obj_{n} *r = (aw_obj_{n} *)o;\n{body}    return 0;\n}}\n",
        m = mangle(t),
    )
}

/// A union from Python: the bytes it came from C with, unchanged; otherwise
/// exactly one member set, converted into the union's storage.
pub(super) fn union_in_converter(t: &Type, r: &antweft_core::Record) -> String {
    let n = &r.name;
    let names: Vec<&str> = r.fields.iter().map(|f| f.name.as_str()).collect();
    let mut count = String::new();
    let mut body = String::new();
    for f in &r.fields {
        let fl = &f.name;
        let set = format!("(r->f_{fl} && r->f_{fl} != Py_None)");
        let _ = writeln!(count, "    set += {set};");
        let _ = write!(
            body,
            "    if {set} {{\n    snprintf(p, sizeof p, \"%s.%s\", path, {q});\n",
            q = c_str(fl)
        );
        if is_array_field(f) {
            body.push_str(&array_field_in(f, &format!("r->f_{fl}")));
        } else if let Some(len) = f.len {
            let _ = write!(
                body,
                "    {{\n        aw_list l;\n        if (aw_in_{m}(r->f_{fl}, fn, p, a, &l) < 0) return -1;\n        \
                 if (l.len != {len}) {{\n            PyErr_Format(PyExc_TypeError, \"%s() argument '%s' must have {len} items, not %zu\", fn, p, l.len);\n            return -1;\n        }}\n        \
                 memcpy(out->f_{fl}, l.ptr, sizeof out->f_{fl});\n    }}\n",
                m = mangle(&f.ty),
            );
        } else if inline(&f.ty) {
            body.push_str(&number_in(
                &f.ty,
                &format!("r->f_{fl}"),
                "fn",
                "p",
                &format!("out->f_{fl}"),
            ));
        } else {
            let call = match &f.ty {
                Type::String => format!("aw_str_held(r->f_{fl}, fn, p, a, &out->f_{fl})"),
                Type::Bytes => format!("aw_buf_in(r->f_{fl}, fn, p, a, &out->f_{fl})"),
                inner => format!("aw_in_{}(r->f_{fl}, fn, p, a, &out->f_{fl})", mangle(inner)),
            };
            let _ = writeln!(body, "    if ({call} < 0) return -1;");
        }
        body.push_str("    }\n");
    }
    format!(
        "\n/* {n} (a union) from Python. */\nstatic int aw_in_{m}(PyObject *o, const char *fn, const char *path, aw_arena *a, aw_rec_{n} *out) {{\n    \
         char p[256];\n    (void)a;\n    \
         if (!PyObject_TypeCheck(o, aw_base_{n})) {{\n        PyErr_Format(PyExc_TypeError, \"%s() argument '%s' must be {n}, not %.100s\", fn, path, AW_TNAME(Py_TYPE(o)));\n        return -1;\n    }}\n    \
         aw_obj_{n} *r = (aw_obj_{n} *)o;\n    \
         if (r->has_raw) {{\n        memcpy(out, &r->raw, sizeof *out);\n        return 0;\n    }}\n    \
         int set = 0;\n{count}    \
         if (set != 1) {{\n        PyErr_Format(PyExc_TypeError, \"%s() argument '%s' is the union {n}: set exactly one of {}, not %d\", fn, path, set);\n        return -1;\n    }}\n    \
         memset(out, 0, sizeof *out);\n{body}    return 0;\n}}\n",
        names.join(", "),
        m = mangle(t),
    )
}

/// A union to Python: every member read from the same bytes (as `ctypes` does), and the bytes
/// kept, so passing it back sends exactly what C gave.
pub(super) fn union_out_converter(t: &Type, r: &antweft_core::Record) -> String {
    let n = &r.name;
    let mut body = String::new();
    for f in &r.fields {
        let fl = &f.name;
        let value = match f.len {
            None if is_array_field(f) => array_field_out(f, "v", n),
            Some(len) => value_to_python(&f.ty, &format!("((aw_list){{(void *)v.f_{fl}, {len}}})")),
            None if inline(&f.ty) => scalar_to_python(&f.ty, &format!("v.f_{fl}")),
            None => value_to_python(&f.ty, &format!("v.f_{fl}")),
        };
        let _ = writeln!(body, "    if (!(o->f_{fl} = {value})) goto fail;");
    }
    format!(
        "\n/* {n} (a union) to Python. */\nstatic PyObject *aw_out_{m}(aw_rec_{n} v) {{\n    PyTypeObject *t = (PyTypeObject *)aw_cls_{n};\n    \
         aw_obj_{n} *o = (aw_obj_{n} *)((allocfunc)PyType_GetSlot(t, Py_tp_alloc))(t, 0);\n    if (!o) return NULL;\n{body}    o->raw = v;\n    o->has_raw = 1;\n    return (PyObject *)o;\n\
         fail:\n    Py_DECREF(o);\n    return NULL;\n}}\n",
        m = mangle(t),
    )
}

/// `static PyObject *aw_out_rec_<R>(...)`: a new dataclass instance, its fields written directly.
pub(super) fn rec_out_converter(t: &Type, r: &antweft_core::Record) -> String {
    if r.union {
        return union_out_converter(t, r);
    }
    let n = &r.name;
    let mut body = String::new();
    let mut objects = false;
    for f in &r.fields {
        let fl = &f.name;
        if is_array_field(f) {
            objects = true;
            let _ = writeln!(
                body,
                "    if (!(o->f_{fl} = {})) goto fail;",
                array_field_out(f, "v", n)
            );
        } else if let Some(n) = f.len {
            objects = true;
            let _ = writeln!(
                body,
                "    if (!(o->f_{fl} = {})) goto fail;",
                value_to_python(&f.ty, &format!("((aw_list){{(void *)v.f_{fl}, {n}}})"))
            );
        } else if inline(&f.ty) {
            let _ = writeln!(body, "    o->f_{fl} = v.f_{fl};");
        } else {
            objects = true;
            let _ = writeln!(
                body,
                "    if (!(o->f_{fl} = {})) goto fail;",
                value_to_python(&f.ty, &format!("v.f_{fl}"))
            );
        }
    }
    let fail = if objects {
        "fail:\n    Py_DECREF(o);\n    return NULL;\n"
    } else {
        ""
    };
    format!(
        "\n/* {n} to Python. */\nstatic PyObject *aw_out_{m}(aw_rec_{n} v) {{\n    PyTypeObject *t = (PyTypeObject *)aw_cls_{n};\n    \
         aw_obj_{n} *o = (aw_obj_{n} *)((allocfunc)PyType_GetSlot(t, Py_tp_alloc))(t, 0);\n    if (!o) return NULL;\n{body}    return (PyObject *)o;\n{fail}}}\n",
        m = mangle(t),
    )
}

/// Module init code creating each record's frozen dataclass over its C base, dependencies first
/// (so a field's annotation can name an earlier record). `__reduce__` makes
/// `copy`, `deepcopy` and `pickle` work: a C base has no `__dict__` for them to restore.
pub(super) fn record_inits(types: &[Type], module: &str) -> String {
    let mut s = String::new();
    for t in types {
        let Type::Record(r) = t else { continue };
        let n = &r.name;
        // A record holding NumPy arrays compares by value and isn't hashable (arrays aren't).
        let arrays = r.fields.iter().any(is_array_field);
        let mut src = format!(
            "import dataclasses as _dc\n@_dc.dataclass(frozen=True{})\nclass {n}(_base):\n    __slots__ = ()\n",
            if arrays { ", eq=False" } else { "" }
        );
        for f in &r.fields {
            if r.union {
                // A union: each member optional; exactly one is set going in.
                let _ = writeln!(
                    src,
                    "    {}: {} | None = _dc.field(default=None)",
                    f.name,
                    f.ty.python()
                );
                continue;
            }
            // `= field()` says "no default": otherwise dataclasses finds the base's descriptor
            // with getattr and takes it as the default, so a missing argument goes unnoticed.
            // An array's annotation is `object`: `NDArray` isn't a name in the module (and a
            // string annotation makes dataclasses look for the module, which isn't imported yet).
            // The stubs give its real type.
            let ann = if is_array_field(f) {
                "object".to_string()
            } else {
                f.ty.python()
            };
            let _ = writeln!(src, "    {}: {ann} = _dc.field()", f.name);
        }
        if arrays {
            src.push_str(
                "    __hash__ = None\n    def __eq__(self, other):\n        if type(other) is not type(self):\n            return NotImplemented\n        \
                 for f in _dc.fields(self):\n            a, b = getattr(self, f.name), getattr(other, f.name)\n            \
                 if isinstance(a, memoryview) or hasattr(a, '__array__'):\n                \
                 same = (a.tolist() == b.tolist()) if isinstance(a, memoryview) and isinstance(b, memoryview) \
                 else __import__('numpy').array_equal(a, b)\n            else:\n                same = a == b\n            \
                 if not same:\n                return False\n        return True\n",
            );
        }
        src.push_str(
            "    def __reduce__(self):\n        return (type(self), tuple([getattr(self, f.name) for f in _dc.fields(self)]))\n",
        );
        if r.union {
            // The `None` defaults land on the class and would hide the C base's descriptors;
            // `__init__` keeps its own copy of them.
            let _ = writeln!(src, "for _f in _dc.fields({n}):\n    delattr({n}, _f.name)");
        }
        let _ = writeln!(
            s,
            "    if (aw_make_record(m, {}, &aw_spec_{n}, {}, {}, &aw_cls_{n}, &aw_base_{n}) < 0) {{\n        Py_DECREF(m);\n        return NULL;\n    }}",
            c_str(module),
            c_str(&src),
            c_str(n)
        );
    }
    s
}

/// Module init code creating each enum's IntEnum class.
pub(super) fn enum_inits(types: &[Type], module: &str) -> String {
    let mut s = String::new();
    for t in types {
        let Type::Enum(e) = t else { continue };
        let n = &e.name;
        let names: Vec<String> = e.variants.iter().map(|v| c_str(&v.name)).collect();
        let values: Vec<String> = e.variants.iter().map(|v| c_ll(v.value)).collect();
        let _ = writeln!(
            s,
            "    {{\n        static const char *const names[] = {{{}}};\n        static const long long values[] = {{{}}};\n        \
             if (aw_make_enum(m, {}, &aw_e_{n}, names, values, {}) < 0) {{\n            Py_DECREF(m);\n            return NULL;\n        }}\n    }}",
            names.join(", "),
            values.join(", "),
            c_str(module),
            e.variants.len()
        );
    }
    s
}
