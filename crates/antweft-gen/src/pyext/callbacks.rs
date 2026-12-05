//! Python callables native code calls back: plain C function pointers (slots), trampolines,
//! and adapters between C callback shapes.

use super::*;

/// At the wrapper's end: a callback's own exception wins over the result, the native status, or
/// a later conversion error, unchanged. The result was converted (so freed) as usual first:
/// C and Go can't unwind, so their functions still return one after a callback raised.
pub(super) fn callback_wins(s: &mut String, f: &Function, shown: &str) {
    for (i, p) in f.params.iter().enumerate() {
        if is_bare(p) {
            let id = format!("{}_{i}", c_ident(shown));
            let kept = matches!(p.callback, antweft_core::CallbackStyle::Kept { .. });
            // A bare callback's exception is raised like any other; its slot is freed now. A kept
            // one's slot stays, unless the call never happened.
            let raise = if kept {
                String::new()
            } else {
                format!(
                    "        if (cb{i}s->c.type) {{\n            Py_CLEAR(result);\n            PyErr_Clear();\n            PyErr_Restore(cb{i}s->c.type, cb{i}s->c.value, cb{i}s->c.tb);\n            cb{i}s->c.type = cb{i}s->c.value = cb{i}s->c.tb = NULL;\n        }}\n"
                )
            };
            let free_slot = if kept {
                format!("        if (!committed{i} && k{i} >= 0) aw_slot_release(aw_slots_{id}, k{i});\n")
            } else {
                format!("        if (k{i} >= 0) aw_slot_release(aw_slots_{id}, k{i});\n")
            };
            let _ = writeln!(
                s,
                "    if (cb{i}s) {{\n{raise}{free_slot}        aw_slotted_unref(cb{i}s);\n    }}"
            );
            continue;
        }
        if matches!(p.ty, Type::Callback { .. }) {
            let _ = writeln!(
                s,
                "    if (cb{i}.type) {{\n        Py_CLEAR(result);\n        PyErr_Clear();\n        PyErr_Restore(cb{i}.type, cb{i}.value, cb{i}.tb);\n        cb{i}.type = cb{i}.value = cb{i}.tb = NULL;\n    }}\n    aw_cb_done(&cb{i});"
            );
        }
    }
}

/// A C callback's parameter `k` as the native code passes it: each C parameter's type and name,
/// and how they fill field `f<k>` of the argument struct. Text is `const char *`; a list is the
/// `const T *p, size_t n` pair it came from (`native` spells both types).
fn c_cb_param(k: usize, t: &Type, native: &str) -> (Vec<(String, String)>, String) {
    match t {
        Type::String => (
            vec![("const char *".into(), format!("a{k}"))],
            format!(".f{k} = {{(uint8_t *)a{k}, a{k} ? strlen(a{k}) : 0, 0}}"),
        ),
        Type::List { .. } => {
            let (ptr, len) = native.rsplit_once(", ").unwrap_or((native, "size_t"));
            (
                vec![
                    (ptr.to_string(), format!("a{k}")),
                    (len.to_string(), format!("a{k}_n")),
                ],
                format!(".f{k} = {{(void *)a{k}, (size_t)a{k}_n}}"),
            )
        }
        t => (vec![(c_type(t), format!("a{k}"))], format!(".f{k} = a{k}")),
    }
}

/// The C types of a C callback's parameters, as the native code passes them.
fn c_cb_types(params: &[(Type, String)]) -> Vec<String> {
    params
        .iter()
        .enumerate()
        .flat_map(|(k, (t, n))| c_cb_param(k, t, n).0.into_iter().map(|(ty, _)| ty))
        .collect()
}

/// A callback parameter passed as a plain C function pointer?
pub(super) fn is_bare(p: &antweft_core::Param) -> bool {
    matches!(p.ty, Type::Callback { .. }) && !p.callback.is_context()
}

/// The C type of a plain callback: `R (*)(A..)`, `const char *` for text.
pub(super) fn bare_fn_type(params: &[(Type, String)], result: Option<&Type>) -> String {
    let ps = c_cb_types(params);
    let ps = if ps.is_empty() {
        "void".to_string()
    } else {
        ps.join(", ")
    };
    format!("{} (*)({ps})", result.map_or("void".into(), c_type))
}

/// For each plain-function-pointer callback: its slots, and AW_SLOTS trampolines, each a distinct
/// function with the C signature, reading its own slot. A kept callback
/// also remembers which slot the native code holds, and reports an exception raised
/// later, outside any call, as unraisable: there's no caller to raise it to.
pub(super) fn bare_pools(f: &Function, shown: &str) -> String {
    let mut s = String::new();
    for (i, p) in f.params.iter().enumerate() {
        let Type::Callback { params, result } = &p.ty else {
            continue;
        };
        if p.callback.is_context() {
            continue;
        }
        let kept = matches!(p.callback, antweft_core::CallbackStyle::Kept { .. });
        let id = format!("{}_{i}", c_ident(shown));
        let mut decl = Vec::new();
        let mut names = Vec::new();
        let mut init = Vec::new();
        for (k, (t, native)) in params.iter().enumerate() {
            let (each, i) = c_cb_param(k, t, native);
            for (ty, name) in each {
                decl.push(format!("{ty} {name}"));
                names.push(name);
            }
            init.push(i);
        }
        let ret = result.as_deref().map_or("void".into(), c_type);
        let decl_s = if decl.is_empty() {
            "void".to_string()
        } else {
            decl.join(", ")
        };
        let init_s = if init.is_empty() {
            "0".to_string()
        } else {
            init.join(", ")
        };
        let _ = writeln!(s, "static aw_slotted *aw_slots_{id}[AW_SLOTS];");
        if kept {
            let _ = writeln!(
                s,
                "static int aw_kept_{id} = -1; /* the slot the native code holds */"
            );
        }
        let unraisable = if kept {
            "        if (sl->c.type) {\n            PyErr_Restore(sl->c.type, sl->c.value, sl->c.tb);\n            sl->c.type = sl->c.value = sl->c.tb = NULL;\n            PyErr_WriteUnraisable(sl->c.fn);\n        }\n"
        } else {
            ""
        };
        let mut call_params = vec!["int k".to_string()];
        call_params.extend(decl.iter().cloned());
        match result {
            None => {
                let _ = write!(
                    s,
                    "static void aw_bare_{id}_call({}) {{\n    aw_gil g = aw_gil_take();\n    \
                     aw_slotted *sl = aw_slot_get(aw_slots_{id}, k);\n    if (sl) {{\n        \
                     aw_cbargs_{id} args = {{{init_s}}};\n        (void)aw_tramp_{id}(&sl->c, &args, NULL);\n{unraisable}        \
                     aw_slotted_unref(sl);\n    }}\n    aw_gil_give(g);\n}}\n",
                    call_params.join(", ")
                );
            }
            Some(_) => {
                let _ = write!(
                    s,
                    "static {ret} aw_bare_{id}_call({}) {{\n    {ret} out;\n    memset(&out, 0, sizeof out);\n    \
                     aw_gil g = aw_gil_take();\n    aw_slotted *sl = aw_slot_get(aw_slots_{id}, k);\n    \
                     if (sl) {{\n        aw_cbargs_{id} args = {{{init_s}}};\n        \
                     if (aw_tramp_{id}(&sl->c, &args, &out)) memset(&out, 0, sizeof out);\n{unraisable}        \
                     aw_slotted_unref(sl);\n    }}\n    aw_gil_give(g);\n    return out;\n}}\n",
                    call_params.join(", ")
                );
            }
        }
        let pass = std::iter::once(String::new())
            .chain(names.iter().map(|n| format!(", {n}")))
            .collect::<String>();
        let mut table = Vec::new();
        for k in 0..64 {
            let _ = writeln!(
                s,
                "static {ret} aw_bare_{id}_{k}({decl_s}) {{ {}aw_bare_{id}_call({k}{pass}); }}",
                if result.is_some() { "return " } else { "" }
            );
            table.push(format!("aw_bare_{id}_{k}"));
        }
        let fn_ty = bare_fn_type(params, result.as_deref());
        let ptr_decl = fn_ty.replacen("(*)", &format!("(*const aw_bare_{id}_fns[AW_SLOTS])"), 1);
        let _ = writeln!(s, "static {ptr_decl} = {{{}}};\n", table.join(", "));
    }
    s
}

/// After the native call: a kept callback is now the one the native code holds, so the
/// one it held before is released. Runs only when the call happened.
pub(super) fn kept_commit(s: &mut String, f: &Function, shown: &str) {
    for (i, p) in f.params.iter().enumerate() {
        if matches!(p.callback, antweft_core::CallbackStyle::Kept { .. }) {
            let id = format!("{}_{i}", c_ident(shown));
            let _ = writeln!(
                s,
                "    committed{i} = 1;\n    if (aw_kept_{id} >= 0 && aw_kept_{id} != k{i}) aw_slot_release(aw_slots_{id}, aw_kept_{id});\n    aw_kept_{id} = k{i};"
            );
        }
    }
}

/// One trampoline per callback parameter: native code calls it, from any thread, with its
/// arguments in a struct; it takes the GIL, calls the Python function, and converts the result
/// into the context's arena, which lives until the whole call ends.
pub(super) fn trampolines(f: &Function, shown: &str) -> String {
    let mut s = String::new();
    for (i, p) in f.params.iter().enumerate() {
        let Type::Callback { params, result } = &p.ty else {
            continue;
        };
        let id = format!("{}_{i}", c_ident(shown));
        let fields: String = params
            .iter()
            .enumerate()
            .map(|(k, (t, _))| format!(" {} f{k};", c_type(t)))
            .collect();
        let _ = writeln!(s, "typedef struct {{{fields} char aw_unused; }} aw_cbargs_{id};");
        let n = params.len();
        let mut body = String::new();
        for (k, (t, _)) in params.iter().enumerate() {
            // An array: a NumPy copy, since the native memory is only lent for the call.
            let value = match t {
                Type::Array { item, .. } => {
                    let (kd, size) = super::arrays::kind(item);
                    format!(
                        "aw_array_out(&a->f{k}, '{kd}', {size}, NULL, {})",
                        c_str(&format!("{}() argument {}", p.name, k + 1))
                    )
                }
                t => value_to_python(t, &format!("a->f{k}")),
            };
            let _ = writeln!(body, "        if (!(pa[{k}] = {value})) goto fail;");
        }
        // An array the callback may write into: what Python's copy holds goes back.
        let mut write_back = String::new();
        for (k, (t, _)) in params.iter().enumerate() {
            if matches!(t, Type::Array { mutable: true, .. }) {
                let _ = write!(
                    write_back,
                    "        {{\n            Py_buffer wb;\n            if (PyObject_GetBuffer(pa[{k}], &wb, PyBUF_C_CONTIGUOUS) < 0) goto fail;\n            \
                     if ((size_t)wb.len == a->f{k}.bytes) memcpy(a->f{k}.ptr, wb.buf, a->f{k}.bytes);\n            \
                     PyBuffer_Release(&wb);\n        }}\n"
                );
            }
        }
        let fname = c_str(shown);
        let path = c_str(&format!("{}()", p.name));
        let bad = format!(
            "    aw_cb_bad_result({}, {});\n",
            c_str(&format!("argument '{}()", p.name)),
            c_str(&format!("callback result '{}()", p.name))
        );
        let convert = match result.as_deref() {
            None => String::new(),
            Some(t) => {
                let cty = c_type(t);
                match t {
                    Type::Float { .. } => format!(
                        "        double v;\n        if (aw_float(r, {fname}, {path}, &v) < 0) goto bad;\n        *({cty} *)out = ({cty})v;\n"
                    ),
                    Type::Bool => format!(
                        "        bool v;\n        if (aw_bool(r, {fname}, {path}, &v) < 0) goto bad;\n        *({cty} *)out = v;\n"
                    ),
                    Type::Int { signed: true, bits } => {
                        let (lo, hi) = signed_bounds(*bits);
                        format!(
                            "        long long v;\n        if (aw_signed(r, {fname}, {path}, \"{}\", {lo}, {hi}, &v) < 0) goto bad;\n        *({cty} *)out = ({cty})v;\n",
                            rust_name(t)
                        )
                    }
                    Type::Int { signed: false, bits } => format!(
                        "        unsigned long long v;\n        if (aw_unsigned(r, {fname}, {path}, \"{}\", {}, &v) < 0) goto bad;\n        *({cty} *)out = ({cty})v;\n",
                        rust_name(t),
                        unsigned_max(*bits)
                    ),
                    Type::String => format!(
                        "        if (aw_str_held(r, {fname}, {path}, &c->ar, (aw_buf *)out) < 0) goto bad;\n"
                    ),
                    Type::Bytes => format!(
                        "        if (aw_buf_in(r, {fname}, {path}, &c->ar, (aw_buf *)out) < 0) goto bad;\n"
                    ),
                    // An array: checked like an argument, held in the call's arena until it ends.
                    Type::Array { item, ndim, .. } => {
                        let (kd, size) = super::arrays::kind(item);
                        format!(
                            "        if (aw_array_in(r, {fname}, {path}, '{kd}', {size}, {}, 0, &c->ar, (aw_array *)out) < 0) goto bad;\n",
                            ndim.map_or(-1, i32::from)
                        )
                    }
                    other => format!(
                        "        if (aw_in_{}(r, {fname}, {path}, &c->ar, ({cty} *)out) < 0) goto bad;\n",
                        mangle(other)
                    ),
                }
            }
        };
        let _ = write!(
            s,
            "static int32_t aw_tramp_{id}(void *ctx, const void *args, void *out) {{\n    \
             aw_cb_ctx *c = ctx;\n    const aw_cbargs_{id} *a = args;\n    (void)a;\n    (void)out;\n    \
             aw_gil g = aw_gil_take(); /* a callback takes the GIL */\n    int32_t rc = 0;\n    \
             PyObject *pa[{cap}] = {{0}};\n    PyObject *r = NULL;\n    \
             if (c->type) {{\n        rc = 1; /* it already failed: stop the others too */\n        goto end;\n    }}\n    {{\n{body}        \
             r = aw_vectorcall(c->fn, pa, {n});\n        if (!r) goto fail;\n{write_back}{convert}        goto end;\n    }}\n\
             {bad_label}\
             fail:\n    rc = 1;\n    aw_cb_fail(c);\n\
             end:\n    Py_XDECREF(r);\n    for (int k = 0; k < {cap}; k++) Py_XDECREF(pa[k]);\n    aw_gil_give(g);\n    return rc;\n}}\n\n",
            cap = n.max(1),
            bad_label = if result.is_some() {
                format!("bad:\n{bad}    goto fail;\n")
            } else {
                String::new()
            },
        );
    }
    s
}

/// The C argument(s) passing `v<i>` to the shim.
pub(super) fn pass_arg(t: &Type, i: usize) -> String {
    match t {
        Type::String => format!("(const uint8_t *)v{i}, (size_t)v{i}_n"),
        Type::Bytes => format!("(const uint8_t *)v{i}.buf, (size_t)v{i}.len"),
        Type::List { .. }
        | Type::Option { .. }
        | Type::Enum(_)
        | Type::Record(_)
        | Type::Map { .. }
        | Type::Set { .. }
        | Type::Callback { .. }
        | Type::Array { .. } => format!("v{i}"),
        t => format!("({})v{i}", c_type(t)),
    }
}

/// A C callback's type, `R (*)(A.., void *)`, in the extension's own spelling of each type.
pub(super) fn c_fn_pointer(params: &[(Type, String)], result: Option<&Type>) -> String {
    let mut ps = c_cb_types(params);
    ps.push("void *".into());
    format!("{} (*)({})", result.map_or("void".into(), c_type), ps.join(", "))
}

/// For a C callback, a function with the C signature the user's code calls: it packs the
/// arguments for the trampoline and returns its result, or zero once the Python function has
/// raised (C can't unwind; the exception is raised when the C function returns, decision 2).
pub(super) fn c_adapters(f: &Function, shown: &str) -> String {
    let mut s = String::new();
    for (i, p) in f.params.iter().enumerate() {
        let Type::Callback { params, result } = &p.ty else {
            continue;
        };
        if !p.callback.is_context() {
            continue; // a plain function pointer: the pool's trampolines (bare_pools)
        }
        let id = format!("{}_{i}", c_ident(shown));
        let mut decl = Vec::new();
        let mut init = Vec::new();
        for (k, (t, native)) in params.iter().enumerate() {
            let (each, i) = c_cb_param(k, t, native);
            decl.extend(each.into_iter().map(|(ty, name)| format!("{ty} {name}")));
            init.push(i);
        }
        decl.push("void *ctx".into());
        let ret = result.as_deref().map_or("void".into(), c_type);
        let _ = writeln!(s, "static {ret} aw_cadapt_{id}({}) {{", decl.join(", "));
        let _ = writeln!(
            s,
            "    aw_cbargs_{id} args = {{{}}};",
            if init.is_empty() {
                "0".to_string()
            } else {
                init.join(", ")
            }
        );
        match result {
            None => {
                let _ = writeln!(
                    s,
                    "    (void)aw_tramp_{id}(ctx, &args, NULL);
}}
"
                );
            }
            Some(_) => {
                let _ = writeln!(
                    s,
                    "    {ret} out;
    memset(&out, 0, sizeof out);
    if (aw_tramp_{id}(ctx, &args, &out)) memset(&out, 0, sizeof out);
    return out;
}}
"
                );
            }
        }
    }
    s
}
