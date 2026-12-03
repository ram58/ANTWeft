//! Arrays (NumPy) in the generated wrappers: converting array arguments, filling the sizes
//! Python doesn't pass from their shapes (checking arrays that share a size agree), and making
//! a NumPy array of an array result.

use super::*;
use antweft_core::{Dim, Param};

/// An array item's kind letter and size for the prelude: `('f', 4)` for `float32`.
pub(super) fn kind(item: &Type) -> (char, usize) {
    match item {
        Type::Bool => ('b', 1),
        Type::Int { signed, bits } => (if *signed { 'i' } else { 'u' }, usize::from(*bits / 8)),
        Type::Float { bits } => ('f', usize::from(*bits / 8)),
        other => unreachable!("an array of {other:?}"),
    }
}

/// Declarations for the sizes taken from arrays: each one's value and whether it's set yet.
pub(super) fn declare_sizes(s: &mut String, f: &Function) {
    for (j, p) in f.params.iter().enumerate() {
        if p.shape.as_ref().is_some_and(|sh| sh.array != "return") {
            let _ = writeln!(s, "    unsigned long long d{j} = 0;\n    int set{j} = 0;");
        } else if p.shape.is_some() {
            // A `size_t *` the function fills with its result's size.
            let _ = writeln!(s, "    {} rd{j} = 0;", c_type(&p.ty));
        }
    }
}

/// Converts array argument `i` (Python's argument `a`) into `v<i>`.
pub(super) fn convert(s: &mut String, f: &Function, i: usize, a: usize, shown: &str) {
    let p = &f.params[i];
    let Type::Array { item, ndim, mutable } = &p.ty else {
        unreachable!()
    };
    let (k, size) = kind(item);
    let ndim = match (ndim, p.dims.len()) {
        (Some(n), _) => i32::from(*n),
        (None, 0) => -1,
        (None, n) if p.dims.iter().all(|d| *d == Dim::Any) => {
            let _ = n;
            -1
        }
        (None, n) => n as i32,
    };
    let _ = writeln!(
        s,
        "    if (aw_array_in(args[{a}], {}, {}, '{k}', {size}, {ndim}, {}, &ar, &v{i}) < 0) goto done;",
        c_str(shown),
        c_str(&p.name),
        u8::from(*mutable)
    );
}

/// After every argument is converted: each array's named sizes, checked or filled in.
pub(super) fn check_dims(s: &mut String, f: &Function, shown: &str) {
    let fname = c_str(shown);
    for (i, p) in f.params.iter().enumerate() {
        if !matches!(p.ty, Type::Array { .. }) {
            continue;
        }
        let aname = c_str(&p.name);
        for (axis, d) in p.dims.iter().enumerate() {
            match d {
                Dim::Any => {}
                Dim::Fixed(n) => {
                    let _ = writeln!(
                        s,
                        "    if (aw_dim_fixed(&v{i}, {axis}, {n}, {fname}, {aname}) < 0) goto done;"
                    );
                }
                Dim::Param(name) => {
                    let Some((j, q)) = f.params.iter().enumerate().find(|(_, q)| q.name == *name) else {
                        continue;
                    };
                    if q.shape.is_some() {
                        let from = c_str(&format!(
                            "argument '{}'",
                            first_array_naming(f, name).unwrap_or(&p.name)
                        ));
                        let _ = writeln!(
                            s,
                            "    if (aw_dim_param(&v{i}, {axis}, &d{j}, &set{j}, {}, {fname}, {aname}, {}, {from}) < 0) goto done;",
                            int_max(&q.ty),
                            c_str(name)
                        );
                    } else {
                        // A size Python passes: the array must match it.
                        let _ = writeln!(
                            s,
                            "    if ((long long)v{j} < 0 || aw_dim_fixed(&v{i}, {axis}, (size_t)v{j}, {fname}, {aname}) < 0) {{\n        \
                             if (!PyErr_Occurred()) PyErr_Format(PyExc_ValueError, \"%s() argument '%s' can't be negative\", {fname}, {});\n        goto done;\n    }}",
                            c_str(name)
                        );
                    }
                }
            }
        }
    }
}

fn first_array_naming<'a>(f: &'a Function, dim: &str) -> Option<&'a str> {
    f.params
        .iter()
        .find(|p| p.dims.iter().any(|d| *d == Dim::Param(dim.to_string())))
        .map(|p| p.name.as_str())
}

/// The largest value an integer type holds, as a C expression.
pub(super) fn int_max(t: &Type) -> String {
    match t {
        Type::Int {
            signed: true,
            bits: 64,
        } => "LLONG_MAX".into(),
        Type::Int { signed: true, bits } => format!("{}ULL", (1u128 << (bits - 1)) - 1),
        Type::Int { signed: false, bits } => unsigned_max(*bits),
        _ => "ULLONG_MAX".into(),
    }
}

/// What a C call passes for a size taken from an array, or filled by the function.
pub(super) fn size_arg(p: &Param, j: usize) -> String {
    match &p.shape {
        Some(sh) if sh.array == "return" => format!("&rd{j}"),
        _ => format!("({})d{j}", c_type(&p.ty)),
    }
}

/// C statements making `result` from a C function's array result `r`: its shape from
/// `result_dims`, its memory freed with the array (owned or with the library's destructor),
/// or copied.
pub(super) fn c_result(s: &mut String, f: &Function, where_: &str) {
    let Some(Type::Array { item, .. }) = &f.result else {
        unreachable!()
    };
    let (k, size) = kind(item);
    let _ = writeln!(
        s,
        "    {{\n        aw_array ra;\n        memset(&ra, 0, sizeof ra);\n        ra.ptr = (void *)r;\n        ra.ndim = {};",
        f.result_dims.len()
    );
    for (axis, d) in f.result_dims.iter().enumerate() {
        let value = match d {
            Dim::Fixed(n) => format!("(long long){n}"),
            Dim::Any => "0".into(),
            Dim::Param(name) => {
                let (j, q) = f
                    .params
                    .iter()
                    .enumerate()
                    .find(|(_, q)| q.name == *name)
                    .expect("checked by the scanner");
                match &q.shape {
                    Some(sh) if sh.array == "return" => format!("(long long)rd{j}"),
                    Some(_) => format!("(long long)d{j}"),
                    None => format!("(long long)v{j}"),
                }
            }
        };
        let _ = writeln!(
            s,
            "        if ({value} < 0) {{\n            PyErr_Format(aw_NativeError, \"%s returned a negative size (%lld) along axis {axis}\", {where_}, {value});\n            goto done;\n        }}\n        ra.shape[{axis}] = (size_t)({value});"
        );
    }
    let free = match (&f.free_with, f.frees_result) {
        (Some(d), _) => format!("aw_freewith_{d}"),
        (None, true) => "aw_array_free_c".into(),
        (None, false) => "NULL".into(),
    };
    let _ = writeln!(
        s,
        "        result = aw_array_out(&ra, '{k}', {size}, {free}, {where_});\n    }}"
    );
}

/// An adapter calling the library's own destructor for an array result.
pub(super) fn free_with_adapter(f: &Function) -> String {
    match (&f.result, &f.free_with) {
        (Some(Type::Array { .. }), Some(d)) => format!(
            "static void aw_freewith_{d}(void *p, size_t bytes, size_t align) {{\n    (void)bytes;\n    (void)align;\n    {d}(p);\n}}\n"
        ),
        _ => String::new(),
    }
}
