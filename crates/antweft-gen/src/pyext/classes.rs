//! Native types with methods as Python classes, and docstrings.

use super::*;

/// The text signature CPython reads for `help()` and `inspect.signature`.
/// A class's wrappers, method table and type spec.
pub(super) fn class_code(
    names: &Names,
    c: &antweft_core::Class,
    path: &str,
    lang: Lang,
    go_symbols: &mut Vec<String>,
) -> String {
    let go = lang == Lang::Go;
    // Rust and Go call shims (linked, or looked up in the Go library); C calls the function.
    let emit = |f: &Function, callee: &Callee| {
        if lang == Lang::C {
            wrapper_c(names, f, path, callee)
        } else {
            wrapper(names, f, path, go, callee)
        }
    };
    let n = &c.name;
    let mut s = String::new();
    let mut table = String::new();
    let built = |f: &&Function| crate::not_built_yet(f).is_none();
    let ctor = c.constructor.as_ref().filter(built);
    if let Some(f) = ctor {
        s.push('\n');
        // Errors name the call as written: `Counter(...)`, not `Counter.new(...)`.
        let mut callee = Callee::of_class(names, n, f, None);
        callee.shown = n.clone();
        if go {
            go_symbols.push(callee.symbol.clone());
        }
        s.push_str(&emit(f, &callee));
        let spec = codec_spec(f);
        if spec.is_empty() {
            let _ = writeln!(
                s,
                "static PyObject *aw_new_{n}(PyTypeObject *t, PyObject *args, PyObject *kw) {{\n    (void)t;\n    return aw_call_kw(w_{n}__{}, args, kw);\n}}",
                f.name
            );
        } else {
            // C++ lists of strings and maps: encoded into their byte payload first.
            let _ = writeln!(
                s,
                "static PyObject *aw_new_{n}(PyTypeObject *t, PyObject *args, PyObject *kw) {{\n    (void)t;\n    \
                 PyObject *rt = PyImport_ImportModule(\"antweft\");\n    \
                 PyObject *enc = rt ? PyObject_CallMethod(rt, \"_codec_args\", \"ssO\", {}, {}, args) : NULL;\n    \
                 Py_XDECREF(rt);\n    if (!enc) return NULL;\n    \
                 PyObject *r = aw_call_kw(w_{n}__{}, enc, kw);\n    Py_DECREF(enc);\n    return r;\n}}",
                c_str(n),
                c_str(&spec),
                f.name
            );
        }
    }
    for f in c.statics.iter().filter(built) {
        s.push('\n');
        let callee = Callee::of_class(names, n, f, None);
        if go {
            go_symbols.push(callee.symbol.clone());
        }
        s.push_str(&emit(f, &callee));
        let _ = writeln!(
            table,
            "    {{{}, (PyCFunction)(void (*)(void))w_{n}__{}, METH_FASTCALL | METH_KEYWORDS | METH_STATIC, {}}},",
            c_str(&f.name),
            f.name,
            c_str(&member_doc(f, false))
        );
    }
    for m in c.methods.iter().filter(|m| built(&&m.function)) {
        let f = &m.function;
        let mutable = m.receiver == antweft_core::Receiver::Mut;
        s.push('\n');
        let callee = Callee::of_class(names, n, f, Some(mutable));
        if go {
            go_symbols.push(callee.symbol.clone());
        }
        s.push_str(&emit(f, &callee));
        let _ = writeln!(
            table,
            "    {{{}, (PyCFunction)(void (*)(void))w_{n}__{}, METH_FASTCALL | METH_KEYWORDS, {}}},",
            c_str(&f.name),
            f.name,
            c_str(&member_doc(f, true))
        );
    }
    let _ = write!(
        s,
        "\nstatic PyMethodDef aw_methods_{n}[] = {{\n{table}    \
         {{\"close\", aw_obj_close, METH_NOARGS, \"Free the native object now. Calls after this raise ValueError.\"}},\n    \
         {{\"__enter__\", aw_obj_enter, METH_NOARGS, NULL}},\n    \
         {{\"__exit__\", (PyCFunction)(void (*)(void))aw_obj_exit, METH_FASTCALL, NULL}},\n    {{NULL, NULL, 0, NULL}},\n}};\n\
         static PyMemberDef aw_members_{n}[] = {{\n    {{\"__weaklistoffset__\", Py_T_PYSSIZET, offsetof(aw_object, weak), Py_READONLY, NULL}},\n    {{NULL, 0, 0, 0, NULL}},\n}};\n\
         static PyType_Slot aw_slots_{n}[] = {{{{Py_tp_dealloc, aw_obj_dealloc}}, {{Py_tp_methods, aw_methods_{n}}}, {{Py_tp_members, aw_members_{n}}}, {}{{Py_tp_doc, (void *){}}}, {{0, NULL}}}};\n\
         static PyType_Spec aw_spec_{n} = {{{}, sizeof(aw_object), 0, Py_TPFLAGS_DEFAULT{}, aw_slots_{n}}};\n",
        if ctor.is_some() {
            format!("{{Py_tp_new, aw_new_{n}}}, ")
        } else {
            String::new()
        },
        c_str(&format!(
            "A {n} from {}:{}. Free it with close() or a `with` block, or let it be collected.",
            // Its own file when it has one (a C++ header, a Go module folder's file).
            c.file
                .as_ref()
                .map_or_else(|| path.to_string(), |f| f.to_string_lossy().replace('\\', "/")),
            c.line
        )),
        c_str(&format!("{}.{n}", names.module)),
        // No `new`: only functions make one, so `Inventory()` is a TypeError, not an empty object.
        if ctor.is_some() {
            ""
        } else {
            " | Py_TPFLAGS_DISALLOW_INSTANTIATION"
        },
    );
    s
}

/// The user's C function that frees one object of the class (the scanner found it).
pub(super) fn c_free_function(c: &antweft_core::Class) -> Option<String> {
    c.drop.clone()
}

/// A method's or static function's docstring, with the signature `help()` shows.
pub(super) fn member_doc(f: &Function, method: bool) -> String {
    let params: Vec<&str> = f
        .params
        .iter()
        .filter(|p| p.is_python_arg())
        .map(|p| p.name.as_str())
        .collect();
    let sig = if method {
        format!(
            "($self{}{})",
            if params.is_empty() { "" } else { ", " },
            params.join(", ")
        )
    } else {
        format!("({})", params.join(", "))
    };
    // The doc comment (Rust `///`, Go `//`, C's comment above it) follows the signature.
    let text = f.doc.as_deref().map_or(String::new(), |d| format!("\n\n{d}"));
    format!("{}{sig}\n--\n\n{}{text}", f.name, f.python_signature())
}

/// The `antweft._codec` call that gives `target`'s `name` (`m` for a module function) its list and
/// dict arguments and result; empty when it has none.
pub(super) fn codec_init(target: &str, name: &str, f: &Function) -> String {
    let spec = codec_spec(f);
    if spec.is_empty() {
        return String::new();
    }
    format!(
        "    {{\n        PyObject *rt = PyImport_ImportModule(\"antweft\");\n        PyObject *r = rt ? PyObject_CallMethod(rt, \"_codec\", \"Oss\", {target}, {}, {}) : NULL;\n        Py_XDECREF(rt);\n        if (!r) {{\n            Py_DECREF(m);\n            return NULL;\n        }}\n        Py_DECREF(r);\n    }}\n",
        c_str(name),
        c_str(&spec)
    )
}

/// `f`'s list and dict arguments by Python position and its result: `0:ls 2:msi ret:ls`.
fn codec_spec(f: &Function) -> String {
    let codec_kind = |native: &str| {
        native.find("aw_codec_").map(|i| {
            native[i + "aw_codec_".len()..]
                .chars()
                .take_while(|c| c.is_alphanumeric())
                .collect::<String>()
        })
    };
    let mut spec: Vec<String> = f
        .params
        .iter()
        .filter(|p| p.is_python_arg())
        .enumerate()
        .filter_map(|(i, p)| codec_kind(&p.native).map(|k| format!("{i}:{k}")))
        .collect();
    if let Some(k) = f.native_result.as_deref().and_then(codec_kind) {
        spec.push(format!("ret:{k}"));
    }
    spec.join(" ")
}

/// Module init code for module functions taking or returning C++ lists of strings and maps.
pub(super) fn function_codec_inits(module: &Module) -> String {
    if module.lang != Lang::C {
        return String::new();
    }
    module
        .functions
        .iter()
        .map(|f| codec_init("m", &f.name, f))
        .collect()
}

/// Module init code creating each class's type.
pub(super) fn class_inits(module: &Module) -> String {
    let mut s = String::new();
    for c in &module.classes {
        if module.lang == Lang::C && c_free_function(c).is_none() {
            continue;
        }
        let n = &c.name;
        let _ = writeln!(
            s,
            "    if (!(aw_cls_{n} = PyType_FromSpec(&aw_spec_{n})) || PyModule_AddObjectRef(m, {}, aw_cls_{n}) < 0) {{\n        Py_DECREF(m);\n        return NULL;\n    }}",
            c_str(n)
        );
        // C++ lists of strings and maps cross as a byte payload: `antweft._codec` gives the
        // methods (and the constructor, as `__new__`) `list`/`dict` arguments and results.
        let members = c
            .methods
            .iter()
            .map(|m| (m.function.name.as_str(), &m.function))
            .chain(c.statics.iter().map(|f| (f.name.as_str(), f)));
        for (name, f) in members {
            s.push_str(&codec_init(&format!("aw_cls_{n}"), name, f));
        }
        // `async` methods and static functions: awaitable (`antweft._make_async`); Go methods
        // taking a `context.Context` are cancellable with their task (`antweft._make_cancellable`,
        // which cancels through the module).
        for (helper, cancellable) in [("_make_async", false), ("_make_cancellable", true)] {
            let awaitable: Vec<&str> = c
                .methods
                .iter()
                .map(|m| &m.function)
                .chain(c.statics.iter())
                .filter(|f| f.is_async && crate::not_built_yet(f).is_none())
                .filter(|f| f.params.first().is_some_and(|p| p.is_go_context()) == cancellable)
                .map(|f| f.name.as_str())
                .collect();
            if awaitable.is_empty() {
                continue;
            }
            let _ = writeln!(
                s,
                "    {{\n        PyObject *rt = PyImport_ImportModule(\"antweft\");\n        PyObject *r = rt ? PyObject_CallMethod(rt, \"{helper}\", \"OsO\", aw_cls_{n}, {}, m) : NULL;\n        Py_XDECREF(rt);\n        if (!r) {{\n            Py_DECREF(m);\n            return NULL;\n        }}\n        Py_DECREF(r);\n    }}",
                c_str(&awaitable.join(" "))
            );
        }
        // Operator methods (`__eq__`, `__add__`, ...) become Python's operators.
        const OPERATORS: &[&str] = &[
            "__eq__",
            "__ne__",
            "__lt__",
            "__le__",
            "__gt__",
            "__ge__",
            "__add__",
            "__sub__",
            "__mul__",
            "__truediv__",
        ];
        let ops: Vec<&str> = c
            .methods
            .iter()
            .map(|x| x.function.name.as_str())
            .filter(|n| OPERATORS.contains(n))
            .collect();
        if !ops.is_empty() {
            let _ = writeln!(
                s,
                "    {{\n        PyObject *rt = PyImport_ImportModule(\"antweft\");\n        PyObject *r = rt ? PyObject_CallMethod(rt, \"_operators\", \"Os\", aw_cls_{n}, {}) : NULL;\n        Py_XDECREF(rt);\n        if (!r) {{\n            Py_DECREF(m);\n            return NULL;\n        }}\n        Py_DECREF(r);\n    }}",
                c_str(&ops.join(" "))
            );
        }
    }
    s
}

pub(super) fn doc(f: &Function) -> String {
    let params: Vec<&str> = f
        .params
        .iter()
        .filter(|p| p.is_python_arg())
        .map(|p| p.name.as_str())
        .collect();
    let sig = if params.is_empty() {
        "($module)".to_string()
    } else {
        format!("($module, {})", params.join(", "))
    };
    // The doc comment (Rust `///`, Go `//`, C's comment above it) follows the signature.
    let text = f.doc.as_deref().map_or(String::new(), |d| format!("\n\n{d}"));
    format!("{}{sig}\n--\n\n{}{text}", f.name, f.python_signature())
}
