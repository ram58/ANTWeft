//! Finds the exported functions in a Go file and describes them in the type core.
//!
//! - **Exported:** every top-level `func` whose name starts with a capital letter, as Go itself
//!   decides what a package exports. Methods arrive with objects.
//! - **Parsed with tree-sitter-go**, like C with tree-sitter-c: no Go helper
//!   program to ship.
//! - **Errors:** a final `error` result becomes `antweft.NativeError`; a Go panic becomes
//!   `antweft.GoPanic` (both in the generated wrappers).
//! - **The GIL:** Go calls always release it (the GIL policy): a call into Go costs far more than
//!   releasing does, and Go code often waits on I/O or channels.

use antweft_core::{
    Class, Enum, Field, Function, Gil, Lang, Method, Module, Param, Receiver, Record, Skipped, Type, Variant,
};
use std::collections::HashMap;
use std::path::Path;
use tree_sitter::{Node, Parser};

/// A syntax error that stops the whole file from being read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanError {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

/// Scan one Go file into a module.
pub fn scan(module: &str, path: &Path, source: &str) -> Result<Module, ScanError> {
    scan_with(module, path, source, &|_| None)
}

/// Looks up a C type by name in the file's cgo preamble and the headers it includes: a number,
/// or a function pointer typedef. `None` if it isn't defined there.
pub type CTypeLookup<'a> = &'a dyn Fn(&str) -> Option<Result<Type, String>>;

/// [`scan`], with C types resolved by `c_type`, so an `//export` function written with cgo types
/// can be called through its C signature.
pub fn scan_with(module: &str, path: &Path, source: &str, c_type: CTypeLookup) -> Result<Module, ScanError> {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_go::LANGUAGE.into())
        .expect("the Go grammar loads");
    let tree = parser.parse(source, None).expect("parsing doesn't time out");
    let root = tree.root_node();
    if root.has_error() {
        let bad = first_error(root).unwrap_or(root);
        let at = bad.start_position();
        let near = text(source, bad).lines().next().unwrap_or("").trim().to_string();
        return Err(ScanError {
            line: at.row + 1,
            column: at.column + 1,
            message: if bad.is_missing() {
                format!("syntax error: missing `{}`", bad.kind())
            } else if near.is_empty() {
                "syntax error".into()
            } else {
                format!("syntax error near `{}`", truncate(&near, 40))
            },
        });
    }
    let lines: Vec<&str> = source.lines().collect();
    let decls = Decls::collect(source, root);
    let mut m = Module {
        name: module.to_string(),
        lang: Lang::Go,
        path: path.to_path_buf(),
        functions: Vec::new(),
        skipped: Vec::new(),
        go_package: None,
        classes: Vec::new(),
        cargo: None,
        go_mod: None,
        c_lib: None,
    };
    let mut cursor = root.walk();
    for node in root.children(&mut cursor) {
        match node.kind() {
            "package_clause" => {
                let mut c = node.walk();
                m.go_package = node
                    .children(&mut c)
                    .find(|n| n.kind() == "package_identifier")
                    .map(|n| text(source, n).to_string());
            }
            "function_declaration" => {
                let Some(name) = node.child_by_field_name("name").map(|n| text(source, n)) else {
                    continue;
                };
                if !is_exported(name) || marked(&lines, node, "skip") {
                    continue;
                }
                let line = node.start_position().row + 1;
                // An `//export` function with cgo types is a C function in the Go library
                // .
                let exported = exported_as(&lines, node).filter(|_| uses_c_types(source, node));
                let scanned = match &exported {
                    Some(sym) => c_export_function(&decls, node, name, sym, line, c_type),
                    None => function(&decls, node, name, line)
                        .and_then(|f| with_arrays(f, &array_comment(&lines, node))),
                };
                match scanned {
                    Ok(mut f) => {
                        f.doc = doc_above(&lines, node);
                        m.functions.push(f)
                    }
                    Err((reason, hint)) => m.skipped.push(Skipped {
                        name: name.to_string(),
                        line,
                        reason,
                        hint: hint.map(str::to_string),
                        file: None,
                    }),
                }
            }
            "method_declaration" => {
                let Some(name) = node.child_by_field_name("name").map(|n| text(source, n)) else {
                    continue;
                };
                if !is_exported(name) || marked(&lines, node, "skip") {
                    continue;
                }
                let line = node.start_position().row + 1;
                let Some((owner, pointer)) = receiver(source, node) else {
                    continue;
                };
                let shown = format!("{owner}.{name}");
                if !decls.classes.contains(&owner) {
                    m.skipped.push(Skipped {
                        name: shown,
                        line,
                        reason: "a method of a type that isn't a class (a struct with exported methods and an unexported field or a `New...` function)".into(),
                        hint: Some("records (every field exported) cross by copy, so a method would change a copy".into()), file: None,
                    });
                    continue;
                }
                match function(&decls, node, name, line)
                    .and_then(|f| with_arrays(f, &array_comment(&lines, node)))
                {
                    Ok(f) => {
                        let receiver = if pointer { Receiver::Mut } else { Receiver::Shared };
                        class_of(&mut m, &decls, &owner).methods.push(Method {
                            receiver,
                            function: f,
                        });
                    }
                    Err((reason, hint)) => m.skipped.push(Skipped {
                        name: shown,
                        line,
                        reason,
                        hint: hint.map(str::to_string),
                        file: None,
                    }),
                }
            }
            _ => {}
        }
    }
    // `New<Class>` returning the class (or a pointer to it, with or without an error) is its
    // constructor: `Counter(...)` in Python.
    let mut i = 0;
    while i < m.functions.len() {
        let f = &m.functions[i];
        let class = f
            .name
            .strip_prefix("New")
            .filter(|c| decls.classes.contains(*c))
            .map(str::to_string);
        let returns = |c: &str| {
            let inner = match &f.result {
                Some(Type::Result { ok: Some(ok), .. }) => Some(&**ok),
                r => r.as_ref(),
            };
            matches!(inner, Some(Type::Object { name, .. }) if name == c)
                || matches!(inner, Some(Type::Option { some }) if matches!(&**some, Type::Object { name, .. } if name == c))
        };
        match class {
            // A constructor taking a context stays an awaitable function returning the object.
            Some(c) if returns(&c) && !f.is_async => {
                let mut f = m.functions.remove(i);
                // The constructor gives an object or fails: a nil pointer is reported as an error.
                f.result = f.result.map(|r| match r {
                    Type::Option { some } => *some,
                    Type::Result { ok: Some(ok), err } => match *ok {
                        Type::Option { some } => Type::Result { ok: Some(some), err },
                        ok => Type::Result {
                            ok: Some(Box::new(ok)),
                            err,
                        },
                    },
                    r => r,
                });
                class_of(&mut m, &decls, &c).constructor = Some(f);
            }
            _ => i += 1,
        }
    }
    let mut names: Vec<&String> = decls.classes.iter().collect();
    names.sort();
    for c in names {
        class_of(&mut m, &decls, c);
    }
    m.classes.sort_by_key(|c| c.line);
    Ok(m)
}

/// The module's entry for class `name`, created on first use.
fn class_of<'m>(m: &'m mut Module, d: &Decls, name: &str) -> &'m mut Class {
    if let Some(i) = m.classes.iter().position(|c| c.name == name) {
        return &mut m.classes[i];
    }
    let line = d.types.get(name).map_or(0, |&(_, l)| l);
    m.classes.push(Class {
        name: name.to_string(),
        line,
        constructor: None,
        methods: Vec::new(),
        statics: Vec::new(),
        drop: None,
        file: None,
    });
    m.classes.last_mut().expect("just pushed")
}

type Why = (String, Option<&'static str>);

fn function(d: &Decls, node: Node, name: &str, line: usize) -> Result<Function, Why> {
    let src = d.src;
    if node.child_by_field_name("type_parameters").is_some() {
        return Err((
            "a generic function; only concrete signatures can cross".into(),
            Some("export a non-generic wrapper for each type you need"),
        ));
    }
    let mut params = Vec::new();
    if let Some(list) = node.child_by_field_name("parameters") {
        let mut c = list.walk();
        for (i, decl) in list.named_children(&mut c).enumerate() {
            match decl.kind() {
                "parameter_declaration" => {
                    let ty_node = decl.child_by_field_name("type").expect("a parameter has a type");
                    let mut native = text(src, ty_node).to_string();
                    // `ctx context.Context` first: Python awaits the function, and cancelling the
                    // asyncio task cancels the context.
                    if native == "context.Context" {
                        if !params.is_empty() {
                            return Err((
                                "a `context.Context` that isn't the first parameter".into(),
                                Some("take it first, as Go code usually does"),
                            ));
                        }
                        let mut nc = decl.walk();
                        let name = decl
                            .children_by_field_name("name", &mut nc)
                            .next()
                            .map_or_else(|| "ctx".to_string(), |n| text(src, n).to_string());
                        params.push(Param::new(
                            if name == "_" { "ctx".into() } else { name },
                            Type::Int {
                                signed: true,
                                bits: 64,
                            },
                            native,
                        ));
                        continue;
                    }
                    // A `func(..)` parameter, or a named func type: a Python callback.
                    // Its native spelling is the func type itself, which a func literal matches.
                    let func = match ty_node.kind() {
                        "function_type" => Some(ty_node),
                        "type_identifier" => d
                            .types
                            .get(text(src, ty_node))
                            .map(|&(t, _)| t)
                            .filter(|t| t.kind() == "function_type"),
                        _ => None,
                    };
                    let ty = match func {
                        Some(fnode) => {
                            native = text(src, fnode).to_string();
                            d.callback(fnode).map_err(|why| {
                                (
                                    format!("parameter: `{}`, a callback: {why}", text(src, ty_node)),
                                    None,
                                )
                            })?
                        }
                        None => d
                            .go_type(ty_node, &mut Vec::new())
                            .map_err(|why| (format!("parameter: {why}"), None))?,
                    };
                    let mut names = Vec::new();
                    let mut nc = decl.walk();
                    for n in decl.children_by_field_name("name", &mut nc) {
                        names.push(text(src, n).to_string());
                    }
                    if names.is_empty() {
                        names.push(format!("arg{i}"));
                    }
                    for n in names {
                        let n = if n == "_" {
                            format!("arg{}", params.len())
                        } else {
                            n
                        };
                        params.push(Param::new(n, ty.clone(), native.clone()));
                    }
                }
                "variadic_parameter_declaration" => {
                    return Err((
                        "a variadic parameter (`...`)".into(),
                        Some("take a slice instead"),
                    ));
                }
                _ => {}
            }
        }
    }
    let (result, native_result) = match node.child_by_field_name("result") {
        None => (None, None),
        Some(r) => results(d, r)?,
    };
    // Objects: a `*Counter` parameter borrows it for changing; a `*Counter` result is
    // `Counter | None`. Anywhere else (slices, ...) they can't go yet.
    for p in &mut params {
        if let Type::Option { some } = &p.ty
            && let Type::Object { name, mutable: true } = &**some
        {
            p.ty = Type::Object {
                name: name.clone(),
                mutable: true,
            };
        }
        if !matches!(p.ty, Type::Object { .. }) && contains_object(&p.ty) {
            return Err((
                format!(
                    "parameter `{}`: `{}`: objects inside slices can't be passed yet",
                    p.name, p.native
                ),
                None,
            ));
        }
    }
    let result = result.map(|r| unpointer(&r));
    if let Some(r) = &result {
        let inner = match r {
            Type::Result { ok: Some(ok), .. } => &**ok,
            r => r,
        };
        let top = matches!(inner, Type::Object { .. })
            || matches!(inner, Type::Option { some } if matches!(**some, Type::Object { .. }));
        if !top && contains_object(r) {
            return Err((
                format!(
                    "returns `{}`: objects inside slices or structs can't be returned yet",
                    r.python()
                ),
                None,
            ));
        }
    }
    let cancellable = params.first().is_some_and(Param::is_go_context);
    let mut f = Function::new(name.to_string(), params, result, native_result, line);
    f.gil = Gil::Release; // every Go call releases the GIL
    f.is_async = cancellable;
    Ok(f)
}

/// A returned `*Counter` is `Counter | None`, owned by the caller (not borrowed for changing).
fn unpointer(t: &Type) -> Type {
    match t {
        Type::Option { some } if matches!(**some, Type::Object { .. }) => {
            let Type::Object { name, .. } = &**some else {
                unreachable!()
            };
            Type::Option {
                some: Box::new(Type::Object {
                    name: name.clone(),
                    mutable: false,
                }),
            }
        }
        Type::Result { ok: Some(ok), err } => Type::Result {
            ok: Some(Box::new(unpointer(ok))),
            err: err.clone(),
        },
        t => t.clone(),
    }
}

fn contains_object(t: &Type) -> bool {
    match t {
        Type::Object { .. } => true,
        Type::List { item: x, .. } | Type::Option { some: x } | Type::Set { item: x } => contains_object(x),
        Type::Map { key, value } => contains_object(key) || contains_object(value),
        Type::Result { ok, err } => ok.as_deref().is_some_and(contains_object) || contains_object(err),
        Type::Record(r) => r.fields.iter().any(|f| contains_object(&f.ty)),
        _ => false,
    }
}

/// A method's receiver: its type's name, and whether it's a pointer (`(c *Counter)`).
fn receiver(src: &str, method: Node) -> Option<(String, bool)> {
    let list = method.child_by_field_name("receiver")?;
    let decl = list.named_child(0)?;
    let t = decl.child_by_field_name("type")?;
    match t.kind() {
        "pointer_type" => t.named_child(0).map(|i| (text(src, i).to_string(), true)),
        "type_identifier" => Some((text(src, t).to_string(), false)),
        _ => None,
    }
}

fn has_unexported_field(src: &str, st: Node) -> bool {
    let Some(list) = st.named_child(0) else {
        return true;
    };
    let mut c = list.walk();
    let decls: Vec<Node> = list
        .named_children(&mut c)
        .filter(|n| n.kind() == "field_declaration")
        .collect();
    decls.is_empty()
        || decls.iter().any(|d| {
            let mut nc = d.walk();
            let names: Vec<Node> = d.children_by_field_name("name", &mut nc).collect();
            names.is_empty() || names.iter().any(|n| !is_exported(text(src, *n)))
        })
}

/// `T`, `error`, `(T, error)`, with or without names.
fn results(d: &Decls, r: Node) -> Result<(Option<Type>, Option<String>), Why> {
    let src = d.src;
    let native = Some(text(src, r).to_string());
    let types: Vec<Node> = if r.kind() == "parameter_list" {
        let mut c = r.walk();
        let mut out = Vec::new();
        for decl in r.named_children(&mut c) {
            let Some(t) = decl.child_by_field_name("type") else {
                continue;
            };
            let mut nc = decl.walk();
            let count = decl.children_by_field_name("name", &mut nc).count().max(1);
            out.extend(std::iter::repeat_n(t, count));
        }
        out
    } else {
        vec![r]
    };
    let is_error = |n: &Node| text(src, *n) == "error";
    let err = Box::new(Type::String);
    match types.as_slice() {
        [] => Ok((None, None)),
        [e] if is_error(e) => Ok((Some(Type::Result { ok: None, err }), native)),
        [t] => Ok((
            Some(
                d.go_type(*t, &mut Vec::new())
                    .map_err(|w| (format!("returns {w}"), None))?,
            ),
            native,
        )),
        [t, e] if is_error(e) => {
            let ok = d
                .go_type(*t, &mut Vec::new())
                .map_err(|w| (format!("returns {w}"), None))?;
            Ok((
                Some(Type::Result {
                    ok: Some(Box::new(ok)),
                    err,
                }),
                native,
            ))
        }
        _ => Err((
            format!("returns several values (`{}`)", text(src, r)),
            Some("return one value, or a value and an `error`"),
        )),
    }
}

/// A typed constant: its name, and its value or why it couldn't be worked out.
type TypedConst = (String, Result<i64, String>);

/// The file's type and constant declarations, for resolving named types.
struct Decls<'a> {
    src: &'a str,
    /// `type Name <type>`: the type node and the line.
    types: HashMap<String, (Node<'a>, usize)>,
    /// Typed constants, by type name, in source order: (name, value or why not).
    consts: HashMap<String, Vec<TypedConst>>,
    /// Struct types that become Python classes: exported methods, and an
    /// unexported field or a `New<Type>` function.
    classes: std::collections::HashSet<String>,
}

impl<'a> Decls<'a> {
    fn collect(src: &'a str, root: Node<'a>) -> Decls<'a> {
        let mut d = Decls {
            src,
            types: HashMap::new(),
            consts: HashMap::new(),
            classes: Default::default(),
        };
        let mut c = root.walk();
        for node in root.children(&mut c) {
            match node.kind() {
                "type_declaration" => {
                    let mut tc = node.walk();
                    for spec in node.named_children(&mut tc).filter(|n| n.kind() == "type_spec") {
                        if spec.child_by_field_name("type_parameters").is_some() {
                            continue; // generic types can't cross
                        }
                        if let (Some(n), Some(t)) =
                            (spec.child_by_field_name("name"), spec.child_by_field_name("type"))
                        {
                            d.types
                                .insert(text(src, n).to_string(), (t, spec.start_position().row + 1));
                        }
                    }
                }
                "const_declaration" => d.consts_from(node),
                _ => {}
            }
        }
        // Classes: struct types with exported methods and an unexported field or a constructor.
        let mut with_methods = std::collections::HashSet::new();
        let mut constructors = std::collections::HashSet::new();
        let mut c = root.walk();
        for node in root.children(&mut c) {
            let name = node
                .child_by_field_name("name")
                .map(|n| text(src, n))
                .unwrap_or("");
            match node.kind() {
                "method_declaration" if is_exported(name) => {
                    if let Some(r) = receiver(src, node) {
                        with_methods.insert(r.0);
                    }
                }
                "function_declaration" if name.starts_with("New") => {
                    constructors.insert(name["New".len()..].to_string());
                }
                _ => {}
            }
        }
        for name in with_methods {
            if let Some(&(t, _)) = d.types.get(&name)
                && t.kind() == "struct_type"
                && is_exported(&name)
                && (constructors.contains(&name) || has_unexported_field(src, t))
            {
                d.classes.insert(name);
            }
        }
        d
    }

    /// Go's const rules: a spec with no value repeats the previous type and expression, with
    /// `iota` counting the specs.
    fn consts_from(&mut self, decl: Node<'a>) {
        let src = self.src;
        let mut last: (Option<String>, Option<Node<'a>>) = (None, None);
        let mut values: HashMap<String, i64> = HashMap::new();
        let mut c = decl.walk();
        let specs: Vec<Node> = decl
            .named_children(&mut c)
            .filter(|n| n.kind() == "const_spec")
            .collect();
        for (iota, spec) in specs.into_iter().enumerate() {
            let ty = spec.child_by_field_name("type").map(|t| text(src, t).to_string());
            let value = spec.child_by_field_name("value");
            let (ty, value) = if value.is_some() {
                last = (ty.clone(), value);
                (ty, value)
            } else {
                last.clone()
            };
            let mut nc = spec.walk();
            let names: Vec<String> = spec
                .children_by_field_name("name", &mut nc)
                .map(|n| text(src, n).to_string())
                .collect();
            for (k, name) in names.into_iter().enumerate() {
                let expr = value.and_then(|v| v.named_child(u32::try_from(k).ok()?));
                // `Blue = Color(5)` is typed by its conversion.
                let ty = ty.clone().or_else(|| {
                    expr.filter(|e| e.kind() == "call_expression")
                        .and_then(|e| e.child_by_field_name("function"))
                        .map(|f| text(src, f).to_string())
                });
                let v = expr.map_or_else(
                    || Err("no value".to_string()),
                    |e| eval(src, e, iota as i64, &values),
                );
                if let Ok(v) = v {
                    values.insert(name.clone(), v);
                }
                if let Some(ty) = ty {
                    self.consts.entry(ty).or_default().push((name, v));
                }
            }
        }
    }

    /// The type core's type for a Go type, or why it can't cross yet. `seen` catches a record
    /// that contains itself.
    fn go_type(&self, t: Node, seen: &mut Vec<String>) -> Result<Type, String> {
        let src = self.src;
        let shown = text(src, t);
        match t.kind() {
            "type_identifier" if self.classes.contains(shown) => Ok(Type::Object {
                name: shown.to_string(),
                mutable: false,
            }),
            "type_identifier" => match scalar(shown) {
                Some(s) => Ok(s),
                None => self.named(shown, seen),
            },
            "slice_type" => {
                let elem = t
                    .child_by_field_name("element")
                    .expect("a slice has an element type");
                match text(src, elem) {
                    "byte" | "uint8" => Ok(Type::Bytes),
                    _ => Ok(Type::List {
                        item: Box::new(
                            self.go_type(elem, seen)
                                .map_err(|w| format!("`{shown}`: its items are {w}"))?,
                        ),
                        borrowed: false,
                    }),
                }
            }
            "pointer_type" => {
                let inner = t.named_child(0).expect("a pointer has a type");
                if inner.kind() == "pointer_type" {
                    return Err(format!("`{shown}`, a pointer to a pointer"));
                }
                // `*Counter` of a class: a parameter borrows it for changing; a result may be
                // nil (the caller turns this into `Object` / `Option<Object>`).
                if inner.kind() == "type_identifier" && self.classes.contains(text(src, inner)) {
                    let name = text(src, inner).to_string();
                    return Ok(Type::Option {
                        some: Box::new(Type::Object { name, mutable: true }),
                    });
                }
                // A pointer to a cgo type: say so in one sentence.
                if inner.kind() == "qualified_type" && text(src, inner).starts_with("C.") {
                    return Err(format!(
                        "`{shown}` is a cgo pointer; functions Python calls take Go types \
                         (`[]byte`, `[]float64`, `*T` for a Go struct), and can convert to C inside"
                    ));
                }
                // `*T` crosses as `T | None`: nil is None (the type table: "pointer or flag").
                let some = self
                    .go_type(inner, seen)
                    .map_err(|w| format!("`{shown}`: it points to {w}"))?;
                Ok(Type::Option { some: Box::new(some) })
            }
            "parenthesized_type" => match t.named_child(0) {
                Some(inner) => self.go_type(inner, seen),
                None => Err(format!("`{shown}`")),
            },
            // `map[K]V` is a dict; `map[T]struct{}` a set.
            "map_type" => {
                let k = t.child_by_field_name("key").expect("a map has a key type");
                let v = t.child_by_field_name("value").expect("a map has a value type");
                let key = self
                    .go_type(k, seen)
                    .map_err(|w| format!("`{shown}`: its keys are {w}"))?;
                if !matches!(key, Type::Int { .. } | Type::Bool | Type::String | Type::Enum(_)) {
                    return Err(format!(
                        "`{shown}`: its keys are {}; keys must be numbers, `bool`, `string` or enums",
                        key.python()
                    ));
                }
                if text(src, v).replace(' ', "") == "struct{}" {
                    return Ok(Type::Set { item: Box::new(key) });
                }
                let value = self
                    .go_type(v, seen)
                    .map_err(|w| format!("`{shown}`: its values are {w}"))?;
                Ok(Type::Map {
                    key: Box::new(key),
                    value: Box::new(value),
                })
            }
            "array_type" => Err(format!("`{shown}`, a fixed-size array; use a slice")),
            "qualified_type" if shown.starts_with("C.") => Err(format!(
                "`{shown}` is a cgo type; functions Python calls take Go types \
                 (`int32`, `uint64`, `[]byte`, `func(...)`), and can convert to C inside"
            )),
            "qualified_type" => Err(format!("`{shown}`, a type from another package")),
            "interface_type" => Err(format!("`{shown}`, an interface")),
            _ => Err(format!("`{shown}`, which can't cross yet")),
        }
    }

    /// A struct's fixed-size array field (`[3]float32`, `[4][4]float64`) of numbers or `bool`:
    /// its type, and its length (one dimension: a list) or shape (more: an array).
    fn fixed_array(
        &self,
        node: Node,
        seen: &mut Vec<String>,
    ) -> Result<(Type, Option<usize>, Vec<usize>), String> {
        let src = self.src;
        let shown = text(src, node);
        let mut dims = Vec::new();
        let mut cur = node;
        while cur.kind() == "array_type" {
            let n = cur
                .child_by_field_name("length")
                .and_then(|l| text(src, l).trim().parse::<usize>().ok())
                .filter(|n| *n > 0);
            let Some(n) = n else {
                return Err(format!("`{shown}`: its length isn't a number written out"));
            };
            dims.push(n);
            let Some(e) = cur.child_by_field_name("element") else {
                return Err(format!("`{shown}`, which can't cross yet"));
            };
            cur = e;
        }
        let item = self.go_type(cur, seen)?;
        if !matches!(item, Type::Int { .. } | Type::Float { .. } | Type::Bool) {
            return Err(format!(
                "`{shown}`, a fixed-size array of `{}`; only arrays of numbers or `bool` cross (use a slice)",
                text(src, cur)
            ));
        }
        if dims.len() > antweft_core::MAX_DIMS {
            return Err(format!(
                "`{shown}`: at most {} dimensions cross",
                antweft_core::MAX_DIMS
            ));
        }
        Ok(if dims.len() == 1 {
            (
                Type::List {
                    item: Box::new(item),
                    borrowed: false,
                },
                Some(dims[0]),
                Vec::new(),
            )
        } else {
            (
                Type::Array {
                    item: Box::new(item),
                    ndim: Some(dims.len() as u8),
                    mutable: false,
                },
                None,
                dims,
            )
        })
    }

    /// A type declared in this file: an enum (an integer type with constants), a record (a
    /// struct with exported fields), or a named number such as `type Celsius float64`.
    /// A `func(A..) R` parameter's type: what the Python function receives and returns.
    fn callback(&self, f: Node) -> Result<Type, String> {
        let src = self.src;
        let mut params = Vec::new();
        if let Some(list) = f.child_by_field_name("parameters") {
            let mut c = list.walk();
            for decl in list.named_children(&mut c) {
                if decl.kind() != "parameter_declaration" {
                    return Err("it takes `...`".into());
                }
                let tn = decl.child_by_field_name("type").expect("a parameter has a type");
                let t = self
                    .go_type(tn, &mut Vec::new())
                    .map_err(|w| format!("it takes {w}"))?;
                if contains_object(&t) {
                    return Err(format!(
                        "it takes `{}`, an object; callbacks can't receive objects yet",
                        text(src, tn)
                    ));
                }
                let mut nc = decl.walk();
                let count = decl.children_by_field_name("name", &mut nc).count().max(1);
                for _ in 0..count {
                    params.push((t.clone(), text(src, tn).to_string()));
                }
            }
        }
        let result = match f.child_by_field_name("result") {
            None => None,
            Some(r) if r.kind() == "parameter_list" => {
                return Err(format!(
                    "it returns `{}`; a callback returns one value (raise an exception in Python for errors)",
                    text(src, r)
                ));
            }
            Some(r) => {
                let t = self
                    .go_type(r, &mut Vec::new())
                    .map_err(|w| format!("it returns {w}"))?;
                if contains_object(&t) {
                    return Err(format!("it returns `{}`, an object", text(src, r)));
                }
                Some(Box::new(t))
            }
        };
        Ok(Type::Callback { params, result })
    }

    fn named(&self, name: &str, seen: &mut Vec<String>) -> Result<Type, String> {
        let src = self.src;
        let Some(&(t, line)) = self.types.get(name) else {
            return Err(format!(
                "`{name}`, which can't cross yet (it isn't declared in this file)"
            ));
        };
        if let Some(consts) = self.consts.get(name)
            && t.kind() == "type_identifier"
            && matches!(scalar(text(src, t)), Some(Type::Int { .. }))
        {
            let mut variants = Vec::new();
            for (n, v) in consts {
                match v {
                    Ok(v) => variants.push(Variant {
                        name: n.clone(),
                        value: *v,
                    }),
                    Err(why) => return Err(format!("`{name}`, an enum whose constant `{n}` has {why}")),
                }
            }
            return Ok(Type::Enum(Enum {
                name: name.to_string(),
                variants,
                line,
            }));
        }
        match t.kind() {
            "type_identifier" => {
                scalar(text(src, t)).ok_or_else(|| format!("`{name}`, which can't cross yet"))
            }
            "struct_type" => self.record(name, t, line, seen),
            _ => Err(format!("`{name}` (`{}`), which can't cross yet", text(src, t))),
        }
    }

    fn record(&self, name: &str, st: Node, line: usize, seen: &mut Vec<String>) -> Result<Type, String> {
        let src = self.src;
        if seen.iter().any(|n| n == name) {
            return Err(format!("`{name}`, a record that contains itself"));
        }
        seen.push(name.to_string());
        let mut fields = Vec::new();
        let list = st.named_child(0);
        if let Some(list) = list {
            let mut c = list.walk();
            for decl in list
                .named_children(&mut c)
                .filter(|n| n.kind() == "field_declaration")
            {
                let ty_node = decl.child_by_field_name("type").expect("a field has a type");
                let mut nc = decl.walk();
                let names: Vec<String> = decl
                    .children_by_field_name("name", &mut nc)
                    .map(|n| text(src, n).to_string())
                    .collect();
                if names.is_empty() {
                    seen.pop();
                    return Err(format!(
                        "`{name}`: it embeds `{}`, which can't cross yet",
                        text(src, ty_node)
                    ));
                }
                if let Some(hidden) = names.iter().find(|n| !is_exported(n)) {
                    seen.pop();
                    return Err(format!(
                        "`{name}`: field `{hidden}` isn't exported, and records cross field by field"
                    ));
                }
                // A fixed-size array of numbers: a list of exactly N items, or with two or more
                // dimensions a NumPy array of that shape.
                if ty_node.kind() == "array_type" {
                    match self.fixed_array(ty_node, seen) {
                        Ok((ty, len, shape)) => {
                            for n in names {
                                fields.push(Field {
                                    name: n,
                                    ty: ty.clone(),
                                    native: text(src, ty_node).to_string(),
                                    len,
                                    shape: shape.clone(),
                                });
                            }
                            continue;
                        }
                        Err(w) => {
                            seen.pop();
                            return Err(format!("`{name}`: field `{}` is {w}", names[0]));
                        }
                    }
                }
                let ty = match self.go_type(ty_node, seen).and_then(|t| {
                    if contains_object(&t) {
                        Err(format!(
                            "`{}`, a class; records cross by copy, so they can't hold objects",
                            text(src, ty_node)
                        ))
                    } else {
                        Ok(t)
                    }
                }) {
                    Ok(t) => t,
                    Err(w) => {
                        seen.pop();
                        return Err(format!("`{name}`: field `{}` is {w}", names[0]));
                    }
                };
                for n in names {
                    fields.push(Field {
                        name: n,
                        ty: ty.clone(),
                        native: text(src, ty_node).to_string(),
                        len: None,
                        shape: Vec::new(),
                    });
                }
            }
        }
        seen.pop();
        Ok(Type::Record(Record {
            name: name.to_string(),
            fields,
            line,
            union: false,
        }))
    }
}

/// A constant expression's value: literals, `iota`, earlier constants, arithmetic, conversions.
fn eval(src: &str, e: Node, iota: i64, known: &HashMap<String, i64>) -> Result<i64, String> {
    let shown = text(src, e);
    let bad = || format!("the value `{shown}`, which Antweft can't work out");
    match e.kind() {
        "int_literal" => parse_int(shown).ok_or_else(bad),
        "iota" => Ok(iota),
        "identifier" => known.get(shown).copied().ok_or_else(bad),
        "parenthesized_expression" => e
            .named_child(0)
            .map_or_else(|| Err(bad()), |i| eval(src, i, iota, known)),
        "call_expression" => {
            // A conversion such as `Color(5)`; built-in functions (`len`, `min`, ...) aren't.
            let f = e
                .child_by_field_name("function")
                .map(|f| text(src, f))
                .unwrap_or("");
            if matches!(f, "len" | "cap" | "min" | "max" | "complex" | "real" | "imag") || f.contains('.') {
                return Err(bad());
            }
            let args = e.child_by_field_name("arguments").ok_or_else(bad)?;
            match args.named_child_count() {
                1 => eval(src, args.named_child(0).expect("one"), iota, known),
                _ => Err(bad()),
            }
        }
        "unary_expression" => {
            let op = e
                .child_by_field_name("operator")
                .map(|o| text(src, o))
                .unwrap_or("");
            let v = eval(
                src,
                e.child_by_field_name("operand").ok_or_else(bad)?,
                iota,
                known,
            )?;
            match op {
                "-" => v.checked_neg().ok_or_else(bad),
                "+" => Ok(v),
                "^" => Ok(!v),
                _ => Err(bad()),
            }
        }
        "binary_expression" => {
            let l = eval(src, e.child_by_field_name("left").ok_or_else(bad)?, iota, known)?;
            let r = eval(src, e.child_by_field_name("right").ok_or_else(bad)?, iota, known)?;
            let op = e
                .child_by_field_name("operator")
                .map(|o| text(src, o))
                .unwrap_or("");
            let v = match op {
                "+" => l.checked_add(r),
                "-" => l.checked_sub(r),
                "*" => l.checked_mul(r),
                "/" => l.checked_div(r),
                "%" => l.checked_rem(r),
                "<<" => u32::try_from(r).ok().and_then(|r| l.checked_shl(r)),
                ">>" => u32::try_from(r).ok().and_then(|r| l.checked_shr(r)),
                "&" => Some(l & r),
                "|" => Some(l | r),
                "^" => Some(l ^ r),
                "&^" => Some(l & !r),
                _ => None,
            };
            v.ok_or_else(bad)
        }
        _ => Err(bad()),
    }
}

fn parse_int(s: &str) -> Option<i64> {
    let s = s.replace('_', "");
    let (digits, radix) = match s.get(..2).map(str::to_ascii_lowercase).as_deref() {
        Some("0x") => (&s[2..], 16),
        Some("0o") => (&s[2..], 8),
        Some("0b") => (&s[2..], 2),
        _ if s.len() > 1 && s.starts_with('0') => (&s[1..], 8),
        _ => (s.as_str(), 10),
    };
    i64::from_str_radix(digits, radix).ok()
}

fn scalar(name: &str) -> Option<Type> {
    let int = |signed, bits| Some(Type::Int { signed, bits });
    match name {
        "bool" => Some(Type::Bool),
        "int8" => int(true, 8),
        "int16" => int(true, 16),
        "int32" | "rune" => int(true, 32),
        // Go's int and uint are 64 bits on every platform Antweft supports.
        "int64" | "int" => int(true, 64),
        "uint8" | "byte" => int(false, 8),
        "uint16" => int(false, 16),
        "uint32" => int(false, 32),
        "uint64" | "uint" => int(false, 64),
        "float32" => Some(Type::Float { bits: 32 }),
        "float64" => Some(Type::Float { bits: 64 }),
        "string" => Some(Type::String),
        _ => None,
    }
}

/// The `//` comment directly above a declaration, as a docstring (without `//export` and
/// `antweft:` lines).
fn doc_above(lines: &[&str], node: Node) -> Option<String> {
    let start = node.start_position().row;
    let mut above: Vec<&str> = lines[..start.min(lines.len())]
        .iter()
        .rev()
        .map(|l| l.trim())
        .take_while(|l| l.starts_with("//"))
        .map(|l| {
            l.trim_start_matches('/')
                .strip_prefix(' ')
                .unwrap_or(l.trim_start_matches('/'))
        })
        .collect();
    above.reverse();
    antweft_core::doc_text(above)
}

/// The C name of an `//export Name` function: the directive in the comment lines just above it.
fn exported_as(lines: &[&str], node: Node) -> Option<String> {
    let start = node.start_position().row;
    lines[..start.min(lines.len())]
        .iter()
        .rev()
        .map(|l| l.trim())
        .take_while(|l| l.starts_with("//"))
        .find_map(|l| l.strip_prefix("//export ").map(|n| n.trim().to_string()))
}

/// Does the function's signature use cgo types (`C.int`, `*C.uint8_t`)?
fn uses_c_types(src: &str, node: Node) -> bool {
    let sig_end = node
        .child_by_field_name("body")
        .map_or(node.end_byte(), |b| b.start_byte());
    src[node.start_byte()..sig_end].contains("C.")
}

/// cgo's name for a C type, spelled as C spells it: `C.uint` is `unsigned int`.
fn c_spelling(cgo: &str) -> String {
    match cgo {
        "schar" => "signed char".into(),
        "uchar" => "unsigned char".into(),
        "ushort" => "unsigned short".into(),
        "uint" => "unsigned int".into(),
        "ulong" => "unsigned long".into(),
        "longlong" => "long long".into(),
        "ulonglong" => "unsigned long long".into(),
        other => other.to_string(),
    }
}

/// An `//export` function with cgo types, read as the C function it is:
/// `*C.uint8_t` followed by a C integer is bytes and its length, C numbers are numbers, and a C
/// function pointer typedef is a callback (`None` allowed). Go number types work as well.
fn c_export_function(
    d: &Decls,
    node: Node,
    name: &str,
    symbol: &str,
    line: usize,
    c_type: CTypeLookup,
) -> Result<Function, Why> {
    let src = d.src;
    // Each parameter: (name, type node).
    let mut decls: Vec<(String, Node)> = Vec::new();
    if let Some(list) = node.child_by_field_name("parameters") {
        let mut c = list.walk();
        for (i, decl) in list.named_children(&mut c).enumerate() {
            if decl.kind() != "parameter_declaration" {
                return Err(("a variadic parameter (`...`)".into(), None));
            }
            let ty = decl.child_by_field_name("type").expect("a parameter has a type");
            let mut nc = decl.walk();
            let names: Vec<String> = decl
                .children_by_field_name("name", &mut nc)
                .map(|n| text(src, n).to_string())
                .collect();
            if names.is_empty() {
                decls.push((format!("arg{i}"), ty));
            }
            for n in names {
                decls.push((n, ty));
            }
        }
    }
    // One C type: a cgo name (`C.size_t`), or a Go number type.
    let one = |ty: Node| -> Result<(Type, String), String> {
        let t = text(src, ty);
        if let Some(cname) = t.strip_prefix("C.") {
            let spelled = c_spelling(cname);
            return match c_type(&spelled) {
                Some(Ok(found)) => Ok((found, spelled)),
                Some(Err(why)) => Err(why),
                None => Err(format!(
                    "`{t}`, which the file's C preamble and headers don't define"
                )),
            };
        }
        match d.go_type(ty, &mut Vec::new()) {
            Ok(found @ (Type::Int { .. } | Type::Float { .. } | Type::Bool)) => Ok((found, t.to_string())),
            _ => Err(format!(
                "`{t}`; an exported C function takes C or Go numbers, bytes and callbacks"
            )),
        }
    };
    let mut params = Vec::new();
    let mut i = 0;
    while i < decls.len() {
        let (pname, ty) = &decls[i];
        let shown = text(src, *ty);
        // `*C.uint8_t data, C.size_t n`: bytes and their length.
        if ty.kind() == "pointer_type" {
            let inner = text(src, ty.named_child(0).expect("a pointer has a type"));
            let bytes = matches!(inner, "C.uint8_t" | "C.uchar" | "C.char" | "C.schar" | "C.int8_t");
            let len = decls.get(i + 1).map(|(_, t)| one(*t));
            // Any other C number (`*C.float, C.size_t`): a list of it.
            let number = if bytes {
                None
            } else {
                ty.named_child(0)
                    .and_then(|n| one(n).ok())
                    .filter(|(t, _)| matches!(t, Type::Int { .. } | Type::Float { .. }))
                    .map(|(t, _)| t)
            };
            match (bytes, len) {
                (true, Some(Ok((len_ty @ Type::Int { .. }, len_native)))) => {
                    let mut p = Param::new(pname.clone(), Type::Bytes, shown);
                    p.length = Some(antweft_core::Length {
                        native: len_native,
                        ty: len_ty,
                    });
                    params.push(p);
                    i += 2;
                    continue;
                }
                (false, Some(Ok((len_ty @ Type::Int { .. }, len_native)))) if number.is_some() => {
                    let item = number.expect("checked");
                    let mut p = Param::new(
                        pname.clone(),
                        Type::List {
                            item: Box::new(item),
                            borrowed: true,
                        },
                        shown,
                    );
                    p.length = Some(antweft_core::Length {
                        native: len_native,
                        ty: len_ty,
                    });
                    params.push(p);
                    i += 2;
                    continue;
                }
                _ => {
                    return Err((
                        format!("parameter `{pname}`: `{shown}` without a length after it"),
                        Some(
                            "pass bytes as `*C.uint8_t`, or numbers as `*C.float` / `*C.int64_t`, followed by \
                             their length (`C.size_t`)",
                        ),
                    ));
                }
            }
        }
        let (t, native) = one(*ty).map_err(|why| (format!("parameter `{pname}`: {why}"), None))?;
        let mut p = Param::new(pname.clone(), t, native);
        if matches!(p.ty, Type::Callback { .. }) {
            p.callback = antweft_core::CallbackStyle::Bare { nullable: true };
        }
        params.push(p);
        i += 1;
    }
    let (result, native_result) = match node.child_by_field_name("result") {
        None => (None, None),
        Some(r) if r.kind() == "parameter_list" => {
            return Err(("returns more than one value".into(), None));
        }
        Some(r) => {
            let (t, native) = one(r).map_err(|why| (format!("returns {why}"), None))?;
            if matches!(t, Type::Callback { .. }) {
                return Err(("returns a function pointer".into(), None));
            }
            (Some(t), Some(native))
        }
    };
    let mut f = Function::new(name.to_string(), params, result, native_result, line);
    f.native_name = Some(symbol.to_string());
    f.c_export = true;
    Ok(f)
}

fn is_exported(name: &str) -> bool {
    name.starts_with(|c: char| c.is_uppercase())
}

/// `// antweft: <marker>` in the comment lines directly above the declaration.
fn marked(lines: &[&str], node: Node, marker: &str) -> bool {
    let needle = format!("antweft: {marker}");
    let start = node.start_position().row;
    lines[..start.min(lines.len())]
        .iter()
        .rev()
        .map(|l| l.trim())
        .take_while(|l| l.starts_with("//"))
        .any(|l| {
            l.match_indices(&needle)
                .any(|(i, _)| !l[i + needle.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '-'))
        })
}

fn first_error(n: Node) -> Option<Node> {
    if n.is_error() || n.is_missing() {
        return Some(n);
    }
    let mut c = n.walk();
    n.children(&mut c).find_map(first_error)
}

fn text<'a>(src: &'a str, n: Node) -> &'a str {
    &src[n.byte_range()]
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max).collect::<String>())
    }
}

/// The text after `antweft: array` in the comment lines directly above the declaration.
fn array_comment(lines: &[&str], node: Node) -> Vec<String> {
    let start = node.start_position().row;
    lines[..start.min(lines.len())]
        .iter()
        .rev()
        .map(|l| l.trim())
        .take_while(|l| l.starts_with("//"))
        .filter_map(|l| {
            l.find("antweft: array")
                .map(|at| l[at + "antweft: array".len()..].to_string())
        })
        .collect()
}

/// Slices named in `// antweft: array img[h][w][3], mut out[h][w], return[n]` become NumPy
/// arrays: a parameter's slice is the caller's memory (no copy; `mut` lets the function write
/// into it), and its sizes (`h`, `w`) come from the array, so Python doesn't pass them. A
/// returned slice becomes a NumPy array of the shape named, its sizes `int` parameters.
fn with_arrays(mut f: Function, comments: &[String]) -> Result<Function, Why> {
    if comments.is_empty() {
        return Ok(f);
    }
    let mut specs = Vec::new();
    for c in comments {
        specs.extend(
            antweft_core::parse_array_specs(c)
                .map_err(|e| (format!("its `antweft: array` comment: {e}"), None))?,
        );
    }
    let number = |t: &Type| {
        matches!(
            t,
            Type::Int {
                bits: 8 | 16 | 32 | 64,
                ..
            } | Type::Float { .. }
                | Type::Bool
        )
    };
    for spec in &specs {
        let ndim = Some(spec.dims.len() as u8);
        if spec.name == "return" {
            match &f.result {
                Some(Type::List { item, .. }) if number(item) => {
                    f.result = Some(Type::Array {
                        item: item.clone(),
                        ndim,
                        mutable: false,
                    });
                    f.result_dims = spec.dims.clone();
                }
                _ => {
                    return Err((
                        "`antweft: array return[...]` needs a slice of numbers or bool as the result".into(),
                        None,
                    ));
                }
            }
            continue;
        }
        let p = f.params.iter_mut().find(|p| p.name == spec.name).ok_or((
            format!("`antweft: array` names `{}`, which isn't a parameter", spec.name),
            None,
        ))?;
        match &p.ty {
            Type::List { item, .. } if number(item) => {
                p.ty = Type::Array {
                    item: item.clone(),
                    ndim,
                    mutable: spec.mutable,
                };
                p.dims = spec.dims.clone();
            }
            _ => {
                return Err((
                    format!(
                        "parameter `{}` is in `antweft: array` but isn't a slice of numbers or bool",
                        spec.name
                    ),
                    None,
                ));
            }
        }
    }
    // The sizes the arrays name: taken from them, and hidden from Python.
    for spec in specs.iter().filter(|s| s.name != "return") {
        for (axis, d) in spec.dims.iter().enumerate() {
            let antweft_core::Dim::Param(name) = d else {
                continue;
            };
            let q = f.params.iter_mut().find(|q| q.name == *name).ok_or((
                format!("`antweft: array` names the size `{name}`, which isn't a parameter"),
                None,
            ))?;
            if !matches!(q.ty, Type::Int { .. }) {
                return Err((format!("the size `{name}` isn't an integer parameter"), None));
            }
            if q.shape.is_none() {
                q.shape = Some(antweft_core::ShapeOf {
                    array: spec.name.clone(),
                    axis,
                });
            }
        }
    }
    for d in &f.result_dims {
        if let antweft_core::Dim::Param(name) = d
            && !f
                .params
                .iter()
                .any(|q| q.name == *name && matches!(q.ty, Type::Int { .. }))
        {
            return Err((
                format!("the result's size `{name}` isn't an integer parameter"),
                None,
            ));
        }
    }
    f.gil = antweft_core::Gil::for_params(&f.params);
    Ok(f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use antweft_core::Receiver;

    fn scan_src(src: &str) -> Module {
        scan("geo", Path::new("geo.go"), src).expect("parses")
    }

    fn sigs(m: &Module) -> Vec<String> {
        m.functions.iter().map(|f| f.python_signature()).collect()
    }

    #[test]
    fn exported_functions_with_m1_types() {
        let m = scan_src(
            "package geo

import \"errors\"

func Add(a, b int64) int64 { return a + b }
func Scale(x float64, by int) float64 { return x * float64(by) }
func Shout(s string) string { return s }
func Sum(data []byte) uint64 { return 0 }
func Half(x int) (int, error) { return x / 2, nil }
func Save(path string) error { return errors.New(\"no\") }
func Tick() {}
func private() int { return 1 }
// antweft: skip
func Hidden() {}
",
        );
        assert_eq!(m.go_package.as_deref(), Some("geo"));
        assert_eq!(
            sigs(&m),
            vec![
                "Add(a: int, b: int) -> int",
                "Scale(x: float, by: int) -> float",
                "Shout(s: str) -> str",
                "Sum(data: bytes) -> int",
                "Half(x: int) -> int, raises antweft.NativeError",
                "Save(path: str) -> None, raises antweft.NativeError",
                "Tick() -> None",
            ]
        );
        assert!(
            m.functions.iter().all(|f| f.gil == Gil::Release),
            "Go always releases the GIL"
        );
        assert!(m.skipped.is_empty(), "{:?}", m.skipped);
    }

    #[test]
    fn what_cant_cross_yet_says_why() {
        let m = scan_src(
            "package geo

type P struct{ X int }

func (p P) Len() int { return 0 }
func Many() (int, int) { return 1, 2 }
func Gen[T any](x T) T { return x }
func Var(xs ...int) int { return 0 }
func Ptr(p *P) int { return 0 }
func Chan(c chan int) {}
",
        );
        let why: Vec<(String, String)> = m
            .skipped
            .iter()
            .map(|s| (s.name.clone(), s.reason.clone()))
            .collect();
        assert_eq!(why.len(), 5, "{why:?}");
        assert!(why[0].1.contains("a method"), "{why:?}");
        assert!(
            why[1].1.contains("returns several values (`(int, int)`)"),
            "{why:?}"
        );
        assert!(why[2].1.contains("generic"), "{why:?}");
        assert!(why[3].1.contains("variadic"), "{why:?}");
        assert!(why[4].1.contains("`chan int`"), "{why:?}");
        assert_eq!(
            sigs(&m),
            vec!["Ptr(p: P | None) -> int"],
            "a pointer is an option"
        );
    }

    #[test]
    fn slices_structs_pointers_and_enums() {
        let m = scan_src(
            "package geo

type Color int

const (
	Red Color = iota
	Green
	Blue = Color(5)
	Neg Color = -2
	Big Color = 1 << 40
)

const Other = 7

type Tag struct {
	Name   string
	Weight *uint8
}

type Shape struct {
	Label  string
	Points [][]float64
	Tags   []Tag `json:\"tags\"`
	Color  Color
	Origin *Tag
	Data   []byte
}

type Celsius float64

func Area(s Shape) float64 { return 0 }
func Shapes(n int) []Shape { return nil }
func Pick(c Color) *Color { return nil }
func Warm(t Celsius) Celsius { return t }
func Names(xs []string) ([]string, error) { return xs, nil }
",
        );
        assert_eq!(
            sigs(&m),
            vec![
                "Area(s: Shape) -> float",
                "Shapes(n: int) -> list[Shape]",
                "Pick(c: Color) -> Color | None",
                "Warm(t: float) -> float",
                "Names(xs: list[str]) -> list[str], raises antweft.NativeError",
            ]
        );
        let Type::Record(shape) = &m.functions[0].params[0].ty else {
            panic!()
        };
        let fields: Vec<String> = shape
            .fields
            .iter()
            .map(|f| format!("{}: {}", f.name, f.ty.python()))
            .collect();
        assert_eq!(
            fields,
            vec![
                "Label: str",
                "Points: list[list[float]]",
                "Tags: list[Tag]",
                "Color: Color",
                "Origin: Tag | None",
                "Data: bytes"
            ]
        );
        let Type::Enum(color) = &shape.fields[3].ty else {
            panic!()
        };
        let values: Vec<(String, i64)> = color.variants.iter().map(|v| (v.name.clone(), v.value)).collect();
        assert_eq!(
            values,
            vec![
                ("Red".into(), 0),
                ("Green".into(), 1),
                ("Blue".into(), 5),
                ("Neg".into(), -2),
                ("Big".into(), 1 << 40)
            ]
        );
        assert!(m.skipped.is_empty(), "{:?}", m.skipped);
    }

    #[test]
    fn records_and_enums_that_cant_cross_say_why() {
        let m = scan_src(
            "package geo

type Hidden struct {
\tX int
\ty int
}

type Self struct {
\tNext *Self
}

type Embeds struct {
\tHidden
}

type Weird int

const (
\tA Weird = len(\"abc\")
)

func F(h Hidden) {}
func G(s Self) {}
func H(e Embeds) {}
func I(w Weird) {}
func J(m map[float64]int) {}
func K(a [4]int) {}
func L(x *Missing) {}
",
        );
        let why: Vec<String> = m.skipped.iter().map(|s| s.reason.clone()).collect();
        assert_eq!(why.len(), 7, "{why:?}");
        assert!(why[0].contains("field `y` isn't exported"), "{why:?}");
        assert!(why[1].contains("contains itself"), "{why:?}");
        assert!(why[2].contains("embeds `Hidden`"), "{why:?}");
        assert!(
            why[3].contains("constant `A` has the value `len(\"abc\")`"),
            "{why:?}"
        );
        assert!(why[4].contains("keys must be numbers"), "{why:?}");
        assert!(why[5].contains("fixed-size array"), "{why:?}");
        assert!(why[6].contains("isn't declared in this file"), "{why:?}");
    }

    #[test]
    fn types_with_methods_are_classes() {
        let m = scan_src(
            "package geo

type Account struct {
\tOwner   string
\tbalance int64
}

func NewAccount(owner string) *Account { return &Account{Owner: owner} }
func (a *Account) Deposit(n int64) int64 { return 0 }
func (a Account) Balance() int64 { return 0 }
func (a *Account) Absorb(o *Account) {}
func (a *Account) Twin() Account { return *a }
func (a *Account) Find(n string) *Account { return nil }
func (a *Account) All() []Account { return nil }
func Total(a, b *Account) int64 { return 0 }

type Point struct {
\tX, Y float64
}

func (p Point) Len() float64 { return 0 }
",
        );
        assert_eq!(m.classes.len(), 1);
        let c = &m.classes[0];
        assert_eq!(
            c.constructor.as_ref().map(|f| f.python_signature()).as_deref(),
            Some("NewAccount(owner: str) -> Account")
        );
        let methods: Vec<(Receiver, String)> = c
            .methods
            .iter()
            .map(|m| (m.receiver, m.function.python_signature()))
            .collect();
        assert_eq!(
            methods,
            vec![
                (Receiver::Mut, "Deposit(n: int) -> int".into()),
                (Receiver::Shared, "Balance() -> int".into()),
                (Receiver::Mut, "Absorb(o: Account) -> None".into()),
                (Receiver::Mut, "Twin() -> Account".into()),
                (Receiver::Mut, "Find(n: str) -> Account | None".into()),
            ]
        );
        assert_eq!(
            c.methods[2].function.params[0].ty,
            Type::Object {
                name: "Account".into(),
                mutable: true
            }
        );
        assert_eq!(sigs(&m), vec!["Total(a: Account, b: Account) -> int"]);
        let why: Vec<(String, String)> = m
            .skipped
            .iter()
            .map(|s| (s.name.clone(), s.reason.clone()))
            .collect();
        assert!(
            why.iter()
                .any(|(n, r)| n == "Account.All" && r.contains("objects inside slices")),
            "{why:?}"
        );
        assert!(
            why.iter()
                .any(|(n, r)| n == "Point.Len" && r.contains("isn't a class")),
            "{why:?}"
        );
    }

    #[test]
    fn syntax_errors_have_a_line() {
        let e = scan(
            "geo",
            Path::new("geo.go"),
            "package geo\n\nfunc Add(a int) int {\n\treturn a +\n}\n",
        )
        .unwrap_err();
        // The dangling `+` on line 4 (Go's compiler names line 5's `}`; `antweft run` shows that).
        assert_eq!(
            (e.line, e.message.as_str()),
            (4, "syntax error near `+`"),
            "{e:?}"
        );
    }

    #[test]
    fn callbacks() {
        let m = scan_src(
            "package p
type Visitor func(word string)
type Pt struct { X, Y float64 }
type Obj struct { n int }
func NewObj() *Obj { return &Obj{} }
func (o *Obj) Bump() int { o.n++; return o.n }
func Apply(xs []int64, f func(int64) int64) []int64 { return nil }
func Words(text string, visit Visitor) int { return 0 }
func Fold(start float64, f func(acc, x float64) float64) float64 { return 0 }
func Moved(p Pt, f func(Pt) Pt) Pt { return p }
func Fallible(f func(int64) (int64, error)) {}
func Objs(f func(*Obj)) {}
func Variadic(f func(...int64)) {}
func Returned() func(int64) int64 { return nil }
",
        );
        let s = sigs(&m);
        for want in [
            "Apply(xs: list[int], f: Callable[[int], int]) -> list[int]",
            "Words(text: str, visit: Callable[[str], None]) -> int",
            "Fold(start: float, f: Callable[[float, float], float]) -> float",
            "Moved(p: Pt, f: Callable[[Pt], Pt]) -> Pt",
        ] {
            assert!(s.iter().any(|x| x == want), "{want} not in {s:?}");
        }
        let why = |name: &str| {
            m.skipped
                .iter()
                .find(|k| k.name == name)
                .map(|k| k.reason.clone())
                .unwrap_or_default()
        };
        assert!(
            why("Fallible").contains("returns one value"),
            "{}",
            why("Fallible")
        );
        assert!(why("Objs").contains("object"), "{}", why("Objs"));
        assert!(why("Variadic").contains("..."), "{}", why("Variadic"));
        assert!(!why("Returned").is_empty());
        // The native spelling of a named func type is the func type itself.
        let words = m.functions.iter().find(|f| f.name == "Words").unwrap();
        assert_eq!(words.params[1].native, "func(word string)");
    }
}
