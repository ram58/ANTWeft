//! Finds exported C functions and describes them in the type core.
//!
//! The build layer preprocesses the file with the C compiler (`-E`) so
//! macros are expanded; [`own_lines`] keeps only the lines from the user's own file, each at its
//! original line number; tree-sitter-c then parses the signatures (function bodies are skipped).
//! With a `.h`, the exports are the functions it declares that the `.c` defines; without one,
//! every non-`static` function in the `.c`.
//!
//! Annotations are ordinary comments in the user's source, on the declaration or the line above:
//! - `// antweft: skip` hides a function;
//! - `/* antweft: owned */` on a `char *` return: Antweft frees it after copying;
//! - `/* antweft: status */` on an `int` return: nonzero raises `antweft.NativeError`;
//! - `// antweft: array img[h][w][3], mut out[h][w], return[n]`: NumPy arrays (see [`arrays`]).
//!
//! Records and enums are the `struct`s and `enum`s defined in the `.c` file or its `.h`,
//! named by their tag (`struct point`) or their typedef (`Point`).

use antweft_core::{
    ArraySpec, CallbackStyle, Class, Dim, Enum, Field, Function, Lang, Length, Method, Module, Param,
    Receiver, Record, ShapeOf, Skipped, Type, Variant, parse_array_specs,
};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use tree_sitter::{Node, Parser};

/// One preprocessed file, ready to scan.
pub struct CFile<'a> {
    /// From [`own_lines`]: the user's own lines after preprocessing, at their original lines.
    pub own: &'a str,
    /// The file as the user wrote it, for annotations (preprocessing removes comments).
    pub original: &'a str,
}

/// Keep only the preprocessed lines that came from the user's own file, each placed at its
/// original line number, so tree-sitter's rows are the user's line numbers.
///
/// `is_own` gets each line marker's path (unescaped), e.g. `/home/me/proj/img.c`.
pub fn own_lines(preprocessed: &str, is_own: impl Fn(&str) -> bool) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut own = false;
    let mut line = 1usize;
    for text in preprocessed.lines() {
        if let Some((num, path)) = line_marker(text) {
            own = is_own(&path);
            line = num;
            continue;
        }
        if own && !text.trim().is_empty() {
            if out.len() < line {
                out.resize(line, String::new());
            }
            let slot = &mut out[line - 1];
            if !slot.is_empty() {
                slot.push(' ');
            }
            slot.push_str(text);
        }
        line += 1;
    }
    out.join("\n")
}

/// `# 12 "path/to/file.c" 1 3` (GCC and clang) or `#line 12 "file"`: the line number and path.
fn line_marker(text: &str) -> Option<(usize, String)> {
    let rest = text.strip_prefix('#')?;
    let rest = rest.trim_start();
    let rest = rest.strip_prefix("line").unwrap_or(rest).trim_start();
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    let num = digits.parse().ok()?;
    let rest = rest[digits.len()..].trim_start().strip_prefix('"')?;
    let mut path = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => path.push(chars.next()?),
            '"' => return Some((num, path)),
            c => path.push(c),
        }
    }
    None
}

/// A function as written in C, before mapping to the type core.
#[derive(Debug, Clone)]
struct CSig {
    name: String,
    /// 1-based line of the name.
    line: usize,
    /// First line of the whole declaration.
    start_line: usize,
    ret: CType,
    params: Vec<CParam>,
    variadic: bool,
    /// Why the signature can't be read at all, e.g. a function pointer parameter.
    problem: Option<String>,
    /// Parameters the body stores in a file-scope variable, with the line: `g_cb = cb;`. A
    /// callback stored this way outlives the call.
    stores: Vec<(String, usize)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CType {
    /// `int`, `unsigned long`, `uint8_t`, `struct point`, ...
    base: String,
    is_const: bool,
    pointers: usize,
    array: bool,
    /// Each array dimension's size as written (preprocessed, so `#define`s are numbers):
    /// `bids[8]` is `["8"]`.
    sizes: Vec<String>,
    /// A function pointer field: `int32_t (*submit)(const OrderRequest *)`.
    function: bool,
}

impl CType {
    fn spelling(&self) -> String {
        let mut s = String::new();
        if self.is_const {
            s.push_str("const ");
        }
        s.push_str(&self.base);
        if self.pointers > 0 {
            s.push(' ');
            s.push_str(&"*".repeat(self.pointers));
        }
        if self.array {
            s.push_str("[]");
        }
        s
    }
}

#[derive(Debug, Clone)]
struct CParam {
    name: Option<String>,
    ty: CType,
    /// A function-pointer parameter (`int64_t (*f)(int64_t, void *)`): what it returns and takes.
    func: Option<Box<CFn>>,
}

/// A function pointer's type, from a parameter or a `typedef`.
#[derive(Debug, Clone)]
struct CFn {
    ret: CType,
    params: Vec<CParam>,
}

impl CFn {
    fn spelling(&self) -> String {
        let ps: Vec<String> = self.params.iter().map(|p| p.ty.spelling()).collect();
        format!("{} (*)({})", self.ret.spelling(), ps.join(", "))
    }
}

/// A parameter list's parameters (`(void)` is none), and whether it ends in `...`.
fn parse_params(src: &str, params: Node) -> (Vec<CParam>, bool) {
    let mut out = Vec::new();
    let mut variadic = false;
    let mut c = params.walk();
    for p in params.named_children(&mut c) {
        match p.kind() {
            "variadic_parameter" => variadic = true,
            "parameter_declaration" => out.push(parse_param(src, p)),
            _ => {}
        }
    }
    if out.len() == 1
        && out[0].name.is_none()
        && out[0].ty.base == "void"
        && out[0].ty.pointers == 0
        && out[0].func.is_none()
    {
        out.clear();
    }
    (out, variadic)
}

/// One `parameter_declaration`: its name, type, and function-pointer type if it is one.
fn parse_param(src: &str, p: Node) -> CParam {
    let mut ty = CType {
        base: base_type(src, p),
        is_const: has_const(src, p),
        pointers: 0,
        array: false,
        sizes: Vec::new(),
        function: false,
    };
    let mut name = None;
    let mut func = None;
    let mut cur = p.child_by_field_name("declarator");
    while let Some(n) = cur {
        match n.kind() {
            "identifier" => {
                name = Some(text(src, n).to_string());
                break;
            }
            "pointer_declarator" | "abstract_pointer_declarator" if func.is_none() => ty.pointers += 1,
            "array_declarator" | "abstract_array_declarator" => ty.array = true,
            "function_declarator" | "abstract_function_declarator" if func.is_none() => {
                // `R (*f)(A..)`: what was counted so far is the return type; the `*` inside is the
                // pointer to the function.
                let params = n
                    .child_by_field_name("parameters")
                    .map(|ps| parse_params(src, ps).0)
                    .unwrap_or_default();
                func = Some(Box::new(CFn {
                    ret: ty.clone(),
                    params,
                }));
                ty = CType {
                    base: "void".into(),
                    is_const: false,
                    pointers: 1,
                    array: false,
                    sizes: Vec::new(),
                    function: false,
                };
            }
            _ => {}
        }
        cur = n.child_by_field_name("declarator").or_else(|| {
            let mut c2 = n.walk();
            n.named_children(&mut c2).find(|k| {
                k.kind() != "type_qualifier" && k.kind() != "number_literal" && k.kind() != "parameter_list"
            })
        });
    }
    CParam { name, ty, func }
}

fn text<'a>(src: &'a str, node: Node) -> &'a str {
    &src[node.start_byte()..node.end_byte()]
}

/// The names a C file calls as functions (`f(...)`), from its source as written: which other
/// project files it uses. Macros aren't expanded; calls through pointers aren't
/// names and don't count.
pub fn called_functions(src: &str) -> std::collections::BTreeSet<String> {
    let tree = parse(src);
    let mut out = std::collections::BTreeSet::new();
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        if n.kind() == "call_expression"
            && let Some(f) = n.child_by_field_name("function")
            && f.kind() == "identifier"
        {
            out.insert(text(src, f).to_string());
        }
        let mut c = n.walk();
        stack.extend(n.children(&mut c));
    }
    out
}

fn parse(src: &str) -> tree_sitter::Tree {
    let mut parser = Parser::new();
    parser
        .set_language(&tree_sitter_c::LANGUAGE.into())
        .expect("the bundled C grammar matches tree-sitter");
    parser
        .parse(src, None)
        .expect("parsing without a timeout always finishes")
}

/// Top-level, non-`static` function definitions (`defs`) or declarations.
fn functions(src: &str, defs: bool) -> (BTreeMap<String, CSig>, Vec<usize>) {
    let tree = parse(src);
    let mut found = BTreeMap::new();
    let mut unreadable = Vec::new();
    let mut stack: Vec<Node> = {
        let mut c = tree.root_node().walk();
        tree.root_node().children(&mut c).collect()
    };
    stack.reverse();
    while let Some(node) = stack.pop() {
        match node.kind() {
            "linkage_specification" | "declaration_list" => {
                let mut c = node.walk();
                let mut kids: Vec<Node> = node.named_children(&mut c).collect();
                kids.reverse();
                stack.extend(kids);
                continue;
            }
            "ERROR" => {
                unreadable.push(node.start_position().row + 1);
                continue;
            }
            _ => {}
        }
        let wanted = if defs {
            "function_definition"
        } else {
            "declaration"
        };
        if node.kind() != wanted || is_static_or_inline(src, node) {
            continue;
        }
        let declarators: Vec<Node> = if defs {
            node.child_by_field_name("declarator").into_iter().collect()
        } else {
            let mut c = node.walk();
            node.children_by_field_name("declarator", &mut c).collect()
        };
        for d in declarators {
            if let Some(sig) = signature(src, node, d) {
                found.insert(sig.name.clone(), sig);
            }
        }
    }
    (found, unreadable)
}

fn is_static_or_inline(src: &str, node: Node) -> bool {
    let mut c = node.walk();
    node.children(&mut c)
        .any(|k| k.kind() == "storage_class_specifier" && matches!(text(src, k), "static" | "inline"))
}

/// Qualifiers directly on `node` (`const int x`, `int const x`).
fn has_const(src: &str, node: Node) -> bool {
    let mut c = node.walk();
    node.children(&mut c)
        .any(|k| k.kind() == "type_qualifier" && text(src, k) == "const")
}

fn base_type(src: &str, node: Node) -> String {
    node.child_by_field_name("type")
        .map(|t| text(src, t).split_whitespace().collect::<Vec<_>>().join(" "))
        .unwrap_or_default()
}

/// The function's signature, if `declarator` declares a function.
fn signature(src: &str, decl: Node, declarator: Node) -> Option<CSig> {
    // Walk to the function_declarator, counting the pointers of the return type.
    let mut ret_pointers = 0;
    let mut d = declarator;
    loop {
        match d.kind() {
            "function_declarator" => break,
            "pointer_declarator" => ret_pointers += 1,
            "attributed_declarator" | "parenthesized_declarator" => {}
            _ => return None,
        }
        d = d.child_by_field_name("declarator").or_else(|| d.named_child(0))?;
    }
    let name_node = d.child_by_field_name("declarator")?;
    if name_node.kind() != "identifier" {
        return None; // e.g. a function returning a function pointer
    }
    let mut sig = CSig {
        name: text(src, name_node).to_string(),
        line: name_node.start_position().row + 1,
        start_line: decl.start_position().row + 1,
        ret: CType {
            base: base_type(src, decl),
            is_const: has_const(src, decl),
            pointers: ret_pointers,
            array: false,
            sizes: Vec::new(),
            function: false,
        },
        params: Vec::new(),
        variadic: false,
        problem: None,
        stores: Vec::new(),
    };
    let params = d.child_by_field_name("parameters")?;
    let (ps, variadic) = parse_params(src, params);
    sig.params = ps;
    sig.variadic = variadic;
    if let Some(body) = decl.child_by_field_name("body") {
        let names: Vec<String> = sig.params.iter().filter_map(|p| p.name.clone()).collect();
        sig.stores = stored_params(src, body, &names);
    }
    Some(sig)
}

/// Parameters a function body assigns to a variable that is neither a parameter nor declared in
/// the body (so it outlives the call): `g_cb = cb;` gives `("cb", line)`. Assignments through
/// pointers or fields count too (`state->cb = cb;`), since the pointer is kept either way.
fn stored_params(src: &str, body: Node, params: &[String]) -> Vec<(String, usize)> {
    let mut locals: Vec<String> = Vec::new();
    let mut found = Vec::new();
    let mut stack = vec![body];
    let mut assignments = Vec::new();
    while let Some(n) = stack.pop() {
        match n.kind() {
            "declaration" => {
                let mut c = n.walk();
                for d in n.children_by_field_name("declarator", &mut c) {
                    let mut cur = Some(d);
                    while let Some(x) = cur {
                        if x.kind() == "identifier" {
                            locals.push(text(src, x).to_string());
                            break;
                        }
                        // `int (*f)(int)`: the name sits inside parentheses, which have no field.
                        cur = x.child_by_field_name("declarator").or_else(|| x.named_child(0));
                    }
                }
            }
            "assignment_expression" => assignments.push(n),
            _ => {}
        }
        let mut c = n.walk();
        stack.extend(n.named_children(&mut c));
    }
    for a in assignments {
        let (Some(left), Some(right)) = (a.child_by_field_name("left"), a.child_by_field_name("right"))
        else {
            continue;
        };
        let value = text(src, right).trim();
        if !params.iter().any(|p| p == value) {
            continue;
        }
        // The variable assigned: the root identifier of `x`, `s.x`, `p->x` or `*p`.
        let mut root = left;
        while let Some(inner) = root
            .child_by_field_name("argument")
            .or_else(|| root.child_by_field_name("value"))
        {
            root = inner;
        }
        let target = text(src, root).trim();
        if root.kind() == "identifier"
            && !locals.iter().any(|l| l == target)
            && !params.iter().any(|p| p == target)
        {
            found.push((value.to_string(), a.start_position().row + 1));
        }
    }
    found
}

/// A struct or enum as written in C, before mapping to the type core.
#[derive(Debug, Clone)]
enum CDef {
    Struct {
        name: String,
        line: usize,
        fields: Vec<(String, CType)>,
        /// A `union`: the same shape, one shared storage.
        union: bool,
    },
    Enum {
        name: String,
        line: usize,
        /// Each enumerator's name and its value expression, if written.
        values: Vec<(String, Option<String>)>,
    },
}

/// Every struct and enum the file and its header define, by every name that refers to them:
/// `struct point`, `enum color`, and typedef names.
#[derive(Default)]
struct CTypes {
    defs: HashMap<String, CDef>,
    /// `typedef struct point Point;`: `Point` -> `struct point`.
    aliases: HashMap<String, String>,
    /// Types that are classes: the canonical name (`struct counter`) -> the
    /// Python class name (`Counter`).
    classes: HashMap<String, String>,
    /// `typedef int64_t (*map_fn)(int64_t, void *);`: `map_fn` -> its type.
    funcs: HashMap<String, CFn>,
}

impl CTypes {
    fn collect(sources: &[&str]) -> CTypes {
        let mut out = CTypes::default();
        for src in sources {
            let tree = parse(src);
            let root = tree.root_node();
            let mut c = root.walk();
            for node in root.children(&mut c) {
                // `struct point {...};` is a bare specifier at the top level; with a variable or
                // a typedef, the specifier is the declaration's type.
                if node.kind() == "type_definition"
                    && let Some(d) = node.child_by_field_name("declarator")
                    && d.kind() == "function_declarator"
                {
                    // Parsed as a parameter would be: the same shape, a type name for the name.
                    let p = parse_param(src, node);
                    let mut cur = Some(d);
                    let mut name = None;
                    while let Some(n) = cur {
                        if n.kind() == "type_identifier" {
                            name = Some(text(src, n).to_string());
                            break;
                        }
                        cur = n.child_by_field_name("declarator").or_else(|| n.named_child(0));
                    }
                    if let (Some(name), Some(f)) = (name, p.func) {
                        out.funcs.insert(name, *f);
                    }
                    continue;
                }
                let spec = match node.kind() {
                    "struct_specifier" | "enum_specifier" | "union_specifier" => node,
                    "declaration" | "type_definition" => match node.child_by_field_name("type") {
                        Some(s) => s,
                        None => continue,
                    },
                    _ => continue,
                };
                let typedef_names: Vec<String> = if node.kind() == "type_definition" {
                    let mut c2 = node.walk();
                    node.children_by_field_name("declarator", &mut c2)
                        .filter(|d| d.kind() == "type_identifier")
                        .map(|d| text(src, d).to_string())
                        .collect()
                } else {
                    Vec::new()
                };
                let (keyword, is_struct) = match spec.kind() {
                    "struct_specifier" => ("struct", true),
                    "union_specifier" => ("union", true),
                    "enum_specifier" => ("enum", false),
                    _ => continue,
                };
                let tag = spec.child_by_field_name("name").map(|n| text(src, n).to_string());
                let tag_key = tag.as_ref().map(|t| format!("{keyword} {t}"));
                let Some(body) = spec.child_by_field_name("body") else {
                    // `typedef struct point Point;`
                    if let Some(key) = tag_key {
                        for n in typedef_names {
                            out.aliases.insert(n, key.clone());
                        }
                    }
                    continue;
                };
                let name = typedef_names
                    .first()
                    .cloned()
                    .or_else(|| tag.clone())
                    .unwrap_or_default();
                let line = spec.start_position().row + 1;
                let def = if is_struct {
                    let mut nested = Vec::new();
                    let fields = struct_fields(src, body, &name, &mut nested);
                    // Member structs defined inline (`struct { ... } limit;`), named after
                    // their place: `OrderPayload_limit`.
                    for (key, d) in nested {
                        out.defs.insert(key, d);
                    }
                    CDef::Struct {
                        name,
                        line,
                        fields,
                        union: keyword == "union",
                    }
                } else {
                    CDef::Enum {
                        name,
                        line,
                        values: enumerators(src, body),
                    }
                };
                for key in tag_key.into_iter().chain(typedef_names) {
                    out.defs.insert(key, def.clone());
                }
            }
        }
        out
    }

    /// `Counter` and `struct counter` are the same type: its `struct ...` name when there is one.
    fn canonical(&self, base: &str) -> String {
        self.aliases
            .get(base)
            .cloned()
            .unwrap_or_else(|| base.to_string())
    }

    /// The Python class `base` is, if it's a class.
    fn class_of(&self, base: &str) -> Option<String> {
        self.classes.get(&self.canonical(base)).cloned()
    }

    /// A Python name for a C type: its typedef name if it has one, else the tag (`counter`).
    fn python_name(&self, canonical: &str) -> String {
        let mut typedefs: Vec<&String> = self
            .aliases
            .iter()
            .filter(|(_, v)| *v == canonical)
            .map(|(k, _)| k)
            .collect();
        typedefs.sort();
        typedefs
            .first()
            .map(|t| t.to_string())
            .unwrap_or_else(|| canonical.trim_start_matches("struct ").to_string())
    }

    fn get(&self, base: &str) -> Option<&CDef> {
        self.defs
            .get(base)
            .or_else(|| self.aliases.get(base).and_then(|k| self.defs.get(k)))
    }

    /// A struct or enum used by value as the type-core type, or why it can't be.
    fn resolve(
        &self,
        base: &str,
        long_bits: u8,
        warnings: &mut Vec<String>,
        seen: &mut Vec<String>,
    ) -> Option<Result<Type, String>> {
        Some(match self.get(base)? {
            CDef::Enum { name, line, values } => enum_type(name, *line, values),
            CDef::Struct {
                name,
                line,
                fields,
                union,
            } => {
                if seen.contains(name) {
                    return Some(Err(format!("`{base}` contains itself")));
                }
                seen.push(name.clone());
                let mut out = Vec::new();
                let mut functions: Vec<String> = Vec::new();
                for (fname, fty) in fields {
                    let shown = fty.spelling();
                    if fty.function {
                        functions.push(fname.clone());
                        continue;
                    }
                    let mut element = || match scalar(&fty.base, long_bits, warnings) {
                        Some(r) => r.map_err(|why| format!("field `{fname}`: {why}")),
                        None => match self.resolve(&fty.base, long_bits, warnings, seen) {
                            Some(r) => r.map_err(|why| format!("field `{fname}`: {why}")),
                            None => Err(format!(
                                "field `{fname}` is `{shown}`, which isn't defined in this file or its header"
                            )),
                        },
                    };
                    let mut len = None;
                    let mut shape = Vec::new();
                    let ty = if fty.pointers > 0 {
                        Err(format!(
                            "field `{fname}` is a pointer (`{shown}`); pointer fields aren't carried, since who frees them is unclear"
                        ))
                    } else if fty.array {
                        // A fixed-size array: a list of exactly N items.
                        match fty.sizes.as_slice() {
                            [size] => match array_size(size) {
                                Some(n) if n > 0 => {
                                    len = Some(n);
                                    element().map(|item| Type::List {
                                        item: Box::new(item),
                                        borrowed: false,
                                    })
                                }
                                _ => Err(format!(
                                    "field `{fname}` is an array whose size `[{size}]` isn't a number Antweft can read"
                                )),
                            },
                            // Two or more dimensions of numbers: a NumPy array of that shape.
                            sizes => {
                                // The declarator holds the last size outermost, so they're read last first.
                                let dims: Option<Vec<usize>> = sizes
                                    .iter()
                                    .rev()
                                    .map(|s| array_size(s).filter(|n| *n > 0))
                                    .collect();
                                match (dims, element()) {
                                    (_, Err(why)) => Err(why),
                                    (None, _) => Err(format!(
                                        "field `{fname}` is an array whose sizes `{shown}` aren't numbers Antweft can read"
                                    )),
                                    (Some(d), Ok(item))
                                        if matches!(
                                            item,
                                            Type::Int { .. } | Type::Float { .. } | Type::Bool
                                        ) && d.len() <= antweft_core::MAX_DIMS =>
                                    {
                                        let ndim = d.len() as u8;
                                        shape = d;
                                        Ok(Type::Array {
                                            item: Box::new(item),
                                            ndim: Some(ndim),
                                            mutable: false,
                                        })
                                    }
                                    (Some(_), Ok(_)) => Err(format!(
                                        "field `{fname}` is a multi-dimensional array of `{}`; only arrays of numbers have more than one dimension",
                                        fty.base
                                    )),
                                }
                            }
                        }
                    } else {
                        element()
                    };
                    match ty {
                        Ok(ty) => out.push(Field {
                            name: fname.clone(),
                            ty,
                            native: shown,
                            len,
                            shape,
                        }),
                        Err(why) => {
                            seen.pop();
                            return Some(Err(format!("`{base}`: {why}")));
                        }
                    }
                }
                seen.pop();
                if !functions.is_empty() {
                    let names: Vec<String> = functions.iter().map(|f| format!("`{f}`")).collect();
                    return Some(Err(format!(
                        "`{base}`, which holds function pointers ({}) Python can't call; call those \
                         functions directly instead",
                        names.join(", ")
                    )));
                }
                if out.is_empty() {
                    return Some(Err(format!("`{base}` has no fields")));
                }
                Ok(Type::Record(Record {
                    union: *union,
                    name: name.clone(),
                    fields: out,
                    line: *line,
                }))
            }
        })
    }
}

/// The name a field declarator declares: `x`, `*p`, `xs[4]`, `(*f)(int)`.
fn declarator_name(src: &str, d: Node) -> Option<String> {
    let mut cur = Some(d);
    while let Some(n) = cur {
        if matches!(n.kind(), "field_identifier" | "identifier") {
            return Some(text(src, n).to_string());
        }
        cur = n.child_by_field_name("declarator").or_else(|| {
            (n.kind() == "parenthesized_declarator")
                .then(|| n.named_child(0))
                .flatten()
        });
    }
    None
}

/// An array size as preprocessed C writes it: `8`, `0x10`, `8u`, `(8)`. Anything else (an
/// expression, a `sizeof`) is `None`.
fn array_size(size: &str) -> Option<usize> {
    let s = size.trim().trim_start_matches('(').trim_end_matches(')').trim();
    let s = s.trim_end_matches(['u', 'U', 'l', 'L']);
    match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(hex) => usize::from_str_radix(hex, 16).ok(),
        None => s.parse().ok(),
    }
}

fn struct_fields(
    src: &str,
    body: Node,
    parent: &str,
    nested: &mut Vec<(String, CDef)>,
) -> Vec<(String, CType)> {
    let mut out = Vec::new();
    let mut c = body.walk();
    for f in body.named_children(&mut c) {
        if f.kind() != "field_declaration" {
            continue;
        }
        // A struct or union defined in the field itself: `struct { ... } limit;`. It gets a
        // name of its own (`Parent_limit`, or its tag), and the field refers to that.
        let mut base = base_type(src, f);
        if let Some(spec) = f.child_by_field_name("type")
            && matches!(spec.kind(), "struct_specifier" | "union_specifier")
            && let Some(inner) = spec.child_by_field_name("body")
        {
            let keyword = if spec.kind() == "union_specifier" {
                "union"
            } else {
                "struct"
            };
            let first = {
                let mut c3 = f.walk();
                f.children_by_field_name("declarator", &mut c3)
                    .find_map(|d| declarator_name(src, d))
                    .unwrap_or_default()
            };
            let (key, name) = match spec.child_by_field_name("name") {
                Some(tag) => (
                    format!("{keyword} {}", text(src, tag)),
                    text(src, tag).to_string(),
                ),
                None => {
                    let n = format!("{parent}_{first}");
                    (n.clone(), n)
                }
            };
            let fields = struct_fields(src, inner, &name, nested);
            nested.push((
                key.clone(),
                CDef::Struct {
                    name,
                    line: spec.start_position().row + 1,
                    fields,
                    union: keyword == "union",
                },
            ));
            base = key;
        }
        let mut c2 = f.walk();
        for d in f.children_by_field_name("declarator", &mut c2) {
            let mut ty = CType {
                base: base.clone(),
                is_const: has_const(src, f),
                pointers: 0,
                array: false,
                sizes: Vec::new(),
                function: false,
            };
            let mut cur = Some(d);
            let mut name = None;
            while let Some(n) = cur {
                match n.kind() {
                    "field_identifier" | "identifier" => {
                        name = Some(text(src, n).to_string());
                        break;
                    }
                    "pointer_declarator" => ty.pointers += 1,
                    "array_declarator" => {
                        ty.array = true;
                        ty.sizes.push(
                            n.child_by_field_name("size")
                                .map(|z| text(src, z).to_string())
                                .unwrap_or_default(),
                        );
                    }
                    "function_declarator" => {
                        ty.pointers += 1; // a function pointer field
                        ty.function = true;
                    }
                    _ => {}
                }
                // `(*submit)` has no `declarator` field: step inside the parentheses.
                cur = n.child_by_field_name("declarator").or_else(|| {
                    (n.kind() == "parenthesized_declarator")
                        .then(|| n.named_child(0))
                        .flatten()
                });
            }
            if let Some(name) = name {
                out.push((name, ty));
            }
        }
    }
    out
}

fn enumerators(src: &str, body: Node) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    let mut c = body.walk();
    for e in body.named_children(&mut c) {
        if e.kind() != "enumerator" {
            continue;
        }
        let Some(name) = e.child_by_field_name("name") else {
            continue;
        };
        let value = e.child_by_field_name("value").map(|v| text(src, v).to_string());
        out.push((text(src, name).to_string(), value));
    }
    out
}

fn enum_type(name: &str, line: usize, values: &[(String, Option<String>)]) -> Result<Type, String> {
    let mut next: i64 = 0;
    let mut variants = Vec::new();
    for (vname, expr) in values {
        if let Some(e) = expr {
            next = c_int(e)
                .ok_or_else(|| format!("`{name}`: the value of `{vname}` (`{e}`) isn't a plain integer"))?;
        }
        variants.push(Variant {
            name: vname.clone(),
            value: next,
        });
        next = next.wrapping_add(1);
    }
    if variants.is_empty() {
        return Err(format!("`{name}` has no values"));
    }
    Ok(Type::Enum(Enum {
        name: name.to_string(),
        variants,
        line,
    }))
}

/// A C integer constant: `5`, `-1`, `0x1F`, `010`, `0b11`, `7u`, `(3)`.
fn c_int(expr: &str) -> Option<i64> {
    let e = expr.trim();
    if let Some(inner) = e.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        return c_int(inner);
    }
    if let Some(rest) = e.strip_prefix('-') {
        return c_int(rest).map(|v| -v);
    }
    if let Some(rest) = e.strip_prefix('+') {
        return c_int(rest);
    }
    let digits = e.trim_end_matches(['u', 'U', 'l', 'L']);
    let lower = digits.to_ascii_lowercase();
    if let Some(h) = lower.strip_prefix("0x") {
        i64::from_str_radix(h, 16).ok()
    } else if let Some(b) = lower.strip_prefix("0b") {
        i64::from_str_radix(b, 2).ok()
    } else if lower.len() > 1 && lower.starts_with('0') {
        i64::from_str_radix(&lower[1..], 8).ok()
    } else {
        lower.parse().ok()
    }
}

/// The integer, float or bool type of a C base type with no pointers, if it is one.
/// `Err` holds the reason it isn't carried.
fn scalar(base: &str, long_bits: u8, warnings: &mut Vec<String>) -> Option<Result<Type, String>> {
    let int = |signed, bits| Some(Ok(Type::Int { signed, bits }));
    match base {
        "bool" | "_Bool" => return Some(Ok(Type::Bool)),
        "float" => return Some(Ok(Type::Float { bits: 32 })),
        "double" => return Some(Ok(Type::Float { bits: 64 })),
        "int8_t" => return int(true, 8),
        "int16_t" => return int(true, 16),
        "int32_t" => return int(true, 32),
        "int64_t" | "ptrdiff_t" | "intptr_t" | "ssize_t" | "intmax_t" => return int(true, 64),
        "uint8_t" => return int(false, 8),
        "uint16_t" => return int(false, 16),
        "uint32_t" => return int(false, 32),
        "uint64_t" | "size_t" | "uintptr_t" | "uintmax_t" => return int(false, 64),
        _ => {}
    }
    // Keyword types in any order: `unsigned long int`, `long unsigned`, `short`, ...
    let words: Vec<&str> = base.split_whitespace().collect();
    let known = ["signed", "unsigned", "short", "long", "int", "char", "double"];
    if words.is_empty() || !words.iter().all(|w| known.contains(w)) {
        return None;
    }
    let unsigned = words.contains(&"unsigned");
    let longs = words.iter().filter(|w| **w == "long").count();
    if words.contains(&"double") {
        return Some(Err("`long double`, which has no portable size".into()));
    }
    if words.contains(&"char") {
        return Some(match (words.contains(&"signed"), unsigned) {
            (true, _) => Ok(Type::Int {
                signed: true,
                bits: 8,
            }),
            (_, true) => Ok(Type::Int {
                signed: false,
                bits: 8,
            }),
            _ => Err("plain `char`, which is signed on some platforms and unsigned on others".into()),
        });
    }
    let bits = if words.contains(&"short") {
        16
    } else if longs >= 2 {
        64
    } else if longs == 1 {
        let w = format!(
            "`{base}` is 32-bit on Windows but 64-bit on macOS and Linux, so its range depends on \
             the platform; prefer `{u}int64_t` or `{u}int32_t`",
            u = if unsigned { "u" } else { "" },
        );
        if !warnings.contains(&w) {
            warnings.push(w);
        }
        long_bits
    } else {
        32
    };
    Some(Ok(Type::Int {
        signed: !unsigned,
        bits,
    }))
}

/// Does `name` read like the length of the pointer before it (`len`, `size`, `n`, `count`)?
/// A C callback's type: its parameters before the context, and its result.
/// `context`: the last parameter is the `void *` context Antweft fills, not a Python argument.
fn c_callback(func: &CFn, types: &CTypes, long_bits: u8, context: bool) -> Result<Type, String> {
    let one = |t: &CType, what: &str| -> Result<Type, String> {
        if t.pointers == 1 && t.is_const && t.base == "char" && what != "returns" {
            return Ok(Type::String);
        }
        if t.pointers > 0 || t.array {
            return Err(format!(
                "it {what} `{}`; a callback takes numbers, `bool`, enums, records by value, `const char *`, and `const T *p, size_t n` pairs",
                t.spelling()
            ));
        }
        let mut ignored = Vec::new();
        match scalar(&t.base, long_bits, &mut ignored) {
            Some(r) => r,
            None => match types.resolve(&t.base, long_bits, &mut ignored, &mut Vec::new()) {
                Some(Ok(ty @ (Type::Record(_) | Type::Enum(_)))) => Ok(ty),
                _ => Err(format!(
                    "it {what} `{}`, which a callback can't carry",
                    t.spelling()
                )),
            },
        }
    };
    let mut params = Vec::new();
    let own = func.params.len() - usize::from(context);
    let mut k = 0;
    while k < own {
        let p = &func.params[k];
        if p.func.is_some() {
            return Err("it takes a function pointer".into());
        }
        // `const T *p, size_t n`: a list of the n items, as for a C function. Its native spelling
        // is both C types, `const float *, size_t`.
        let next = func.params[..own].get(k + 1);
        if p.ty.pointers == 1
            && p.ty.is_const
            && !p.ty.array
            && let Some(n) = next
            && n.ty.pointers == 0
            && !n.ty.array
            && n.name.as_deref().is_some_and(is_length_name)
            && let Some(Ok(item @ (Type::Int { .. } | Type::Float { .. } | Type::Bool))) =
                scalar(&p.ty.base, long_bits, &mut Vec::new())
            && let Some(Ok(Type::Int { .. })) = scalar(&n.ty.base, long_bits, &mut Vec::new())
        {
            params.push((
                Type::List {
                    item: Box::new(item),
                    borrowed: true,
                },
                format!("{}, {}", p.ty.spelling(), n.ty.spelling()),
            ));
            k += 2;
            continue;
        }
        params.push((one(&p.ty, "takes")?, p.ty.spelling()));
        k += 1;
    }
    let result = if func.ret.base == "void" && func.ret.pointers == 0 {
        None
    } else if func.ret.pointers > 0 {
        return Err(format!(
            "it returns `{}`; a callback can't return a pointer (nothing would own it)",
            func.ret.spelling()
        ));
    } else {
        Some(Box::new(one(&func.ret, "returns")?))
    };
    Ok(Type::Callback { params, result })
}

fn is_length_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    matches!(n.as_str(), "n" | "sz" | "num" | "nbytes")
        || ["len", "size", "count"].iter().any(|w| n.contains(w))
}

const BYTE_POINTEES: &[&str] = &["void", "uint8_t", "unsigned char", "int8_t", "signed char"];

/// A pointer to bytes: the usual byte types, and the payload types Antweft's own C++ wrappers
/// use for lists of strings and maps (`aw_codec_*`, each a `uint8_t`).
fn is_byte_pointee(base: &str) -> bool {
    BYTE_POINTEES.contains(&base) || base.starts_with("aw_codec_")
}

/// Map a C signature onto the type core, or say why it can't be.
fn map(
    sig: &CSig,
    types: &CTypes,
    long_bits: u8,
    owned: bool,
    status: bool,
    out_marked: bool,
) -> Result<Function, (String, Option<&'static str>)> {
    if let Some(p) = &sig.problem {
        return Err((p.clone(), None));
    }
    if sig.name == "main" {
        return Err(("is the program's entry point".into(), None));
    }
    if sig.variadic {
        return Err((
            "takes variable arguments (`...`)".into(),
            Some("export a wrapper with a fixed parameter list"),
        ));
    }
    let mut warnings = Vec::new();
    let mut params = Vec::new();
    // A returned array: `T *f(..., size_t *out_len)`, its length written through the last
    // parameter. That parameter isn't a Python one. `T` is a number, or a
    // struct or an enum.
    let ret_item = (sig.ret.pointers == 1 && !is_byte_pointee(&sig.ret.base) && sig.ret.base != "char")
        .then(|| match scalar(&sig.ret.base, long_bits, &mut Vec::new()) {
            Some(Ok(t)) => Some(t),
            Some(Err(_)) => None,
            None => match types.resolve(&sig.ret.base, long_bits, &mut Vec::new(), &mut Vec::new()) {
                Some(Ok(t @ (Type::Record(_) | Type::Enum(_)))) => Some(t),
                _ => None,
            },
        })
        .flatten();
    // `uint8_t *f(..., size_t *out_len)`: bytes.
    let ret_bytes = sig.ret.pointers == 1 && is_byte_pointee(&sig.ret.base);
    let result_len = (ret_item.is_some() || ret_bytes).then_some(()).and_then(|_| {
        let last = sig.params.last()?;
        let name = last.name.as_deref()?;
        if last.ty.pointers != 1 || last.ty.is_const || !is_length_name(name) {
            return None;
        }
        match scalar(&last.ty.base, long_bits, &mut Vec::new()) {
            Some(Ok(ty @ Type::Int { .. })) => Some(Length {
                native: last.ty.base.clone(),
                ty,
            }),
            _ => None,
        }
    });
    let n_params = sig.params.len() - usize::from(result_len.is_some());
    let mut i = 0;
    while i < n_params {
        let p = &sig.params[i];
        let pname = p.name.clone().unwrap_or_else(|| format!("arg{i}"));
        let shown = p.ty.spelling();
        if p.ty.array {
            return Err((
                format!("parameter `{pname}` is an array (`{shown}`)"),
                Some("take a pointer and its length instead, e.g. `const double *xs, size_t n`"),
            ));
        }
        // A callback: `R (*f)(A.., void *ctx), void *ctx`, or a typedef of one.
        let func = p.func.as_deref().or_else(|| {
            (p.ty.pointers == 0)
                .then(|| types.funcs.get(&p.ty.base))
                .flatten()
        });
        if let Some(func) = func {
            let shown = if p.func.is_some() {
                func.spelling()
            } else {
                p.ty.base.clone()
            };
            let ctx_next = sig
                .params
                .get(i + 1)
                .filter(|_| i + 1 < n_params)
                .is_some_and(|n| n.func.is_none() && n.ty.base == "void" && n.ty.pointers == 1);
            let ctx_last = func
                .params
                .last()
                .is_some_and(|l| l.func.is_none() && l.ty.base == "void" && l.ty.pointers == 1);
            if !ctx_next || !ctx_last {
                // A plain function pointer, without a context: Antweft gives
                // it one of a pool of trampolines. Kept when the body stores it.
                let ty = c_callback(func, types, long_bits, false)
                    .map_err(|why| (format!("parameter `{pname}` (`{shown}`): {why}"), None))?;
                let style = match sig.stores.iter().find(|(p, _)| *p == pname) {
                    Some((_, line)) => CallbackStyle::Kept { line: *line },
                    None => CallbackStyle::Bare { nullable: true },
                };
                let mut param = Param::new(pname, ty, shown);
                param.callback = style;
                params.push(param);
                i += 1;
                continue;
            }
            let ty = c_callback(func, types, long_bits, true)
                .map_err(|why| (format!("parameter `{pname}` (`{shown}`): {why}"), None))?;
            params.push(Param::new(pname, ty, shown));
            i += 2;
            continue;
        }
        // `Counter *` / `const Counter *` of a class: the object.
        if p.ty.pointers == 1
            && let Some(class) = types.class_of(&p.ty.base)
        {
            params.push(Param::new(
                pname,
                Type::Object {
                    name: class,
                    mutable: !p.ty.is_const,
                },
                shown,
            ));
            i += 1;
            continue;
        }
        if p.ty.pointers == 0 {
            match scalar(&p.ty.base, long_bits, &mut warnings) {
                Some(Ok(ty)) => params.push(Param::new(pname, ty, p.ty.base.clone())),
                Some(Err(why)) => {
                    return Err((
                        format!("parameter `{pname}`: {why}"),
                        Some("use a fixed-width type such as `int8_t`, `uint8_t` or `int32_t`"),
                    ));
                }
                None => match types.resolve(&p.ty.base, long_bits, &mut warnings, &mut Vec::new()) {
                    Some(Ok(ty)) => params.push(Param::new(pname, ty, shown)),
                    Some(Err(why)) => return Err((format!("parameter `{pname}`: {why}"), None)),
                    None => {
                        return Err((
                            format!(
                                "parameter `{pname}` is `{shown}`, which isn't a carried type or a struct/enum defined in this file or its header"
                            ),
                            Some(
                                "typedefs must name a supported type directly; records must be defined in the .c or its .h",
                            ),
                        ));
                    }
                },
            }
            i += 1;
            continue;
        }
        // Pointer parameters: text or bytes, optionally followed by their length.
        let next_len = sig.params.get(i + 1).filter(|_| i + 1 < n_params).and_then(|n| {
            let name = n.name.as_deref()?;
            if n.ty.pointers > 0 || !is_length_name(name) {
                return None;
            }
            let mut ignored = Vec::new();
            match scalar(&n.ty.base, long_bits, &mut ignored) {
                Some(Ok(ty @ Type::Int { .. })) => Some(Length {
                    native: n.ty.base.clone(),
                    ty,
                }),
                _ => None,
            }
        });
        let one_level_const = p.ty.pointers == 1 && p.ty.is_const;
        let is_text = one_level_const && p.ty.base == "char";
        let is_bytes = one_level_const && is_byte_pointee(&p.ty.base);
        if is_text || (is_bytes && next_len.is_some()) {
            let ty = if is_text { Type::String } else { Type::Bytes };
            let mut param = Param::new(pname, ty, shown);
            param.length = next_len.clone();
            params.push(param);
            i += if next_len.is_some() { 2 } else { 1 };
            continue;
        }
        // `const T *xs, size_t n`: a list (numbers, records or enums); `const Point *p`: one record.
        if one_level_const && !is_bytes {
            let item = match scalar(&p.ty.base, long_bits, &mut warnings) {
                Some(r) => Some(r),
                None => types.resolve(&p.ty.base, long_bits, &mut warnings, &mut Vec::new()),
            };
            match (item, &next_len) {
                (Some(Err(why)), _) => return Err((format!("parameter `{pname}`: {why}"), None)),
                (Some(Ok(item)), Some(_)) => {
                    let mut param = Param::new(
                        pname,
                        Type::List {
                            item: Box::new(item),
                            borrowed: true,
                        },
                        shown,
                    );
                    param.length = next_len.clone();
                    params.push(param);
                    i += 2;
                    continue;
                }
                (Some(Ok(rec @ Type::Record(_))), None) => {
                    params.push(Param::new(pname, rec, shown));
                    i += 1;
                    continue;
                }
                (Some(Ok(_)), None) => {
                    return Err((
                        format!("parameter `{pname}` is `{shown}` with no length after it"),
                        Some("follow it with its length, e.g. `const double *xs, size_t n`"),
                    ));
                }
                (None, _) => {}
            }
        }
        // `char *out_buf, size_t out_cap` at the end: a text buffer Antweft provides and Python
        // gets back as `str`. Named as an output, followed by a
        // capacity, and only trailing, like out-parameters below.
        if p.ty.pointers == 1
            && !p.ty.is_const
            && p.ty.base == "char"
            && (out_marked || out_named(&pname))
            && let Some(cap) = sig.params.get(i + 1).filter(|_| i + 1 < n_params)
            && cap.ty.pointers == 0
            && cap.name.as_deref().is_some_and(capacity_named)
            && let Some(Ok(cap_ty @ Type::Int { .. })) = scalar(&cap.ty.base, long_bits, &mut Vec::new())
        {
            let trailing = sig.params[i + 2..n_params].iter().all(|q| {
                q.ty.pointers == 1
                    && !q.ty.is_const
                    && (out_marked || q.name.as_deref().is_some_and(out_named))
            });
            if !trailing {
                return Err((
                    format!("parameter `{pname}` is `{shown}`, an output buffer before an input"),
                    Some("put output buffers last"),
                ));
            }
            let mut param = Param::new(pname, Type::String, shown);
            param.out = true;
            param.length = Some(Length {
                native: cap.ty.base.clone(),
                ty: cap_ty,
            });
            params.push(param);
            i += 2;
            continue;
        }
        // `int32_t *out_ids, float *out_scores, size_t out_cap`: arrays Antweft provides and
        // Python gets back as lists. Non-const number pointers named as
        // outputs, sharing the capacity parameter right after them; anywhere in the list, since
        // Python's arguments keep their order without them.
        if p.ty.pointers == 1 && !p.ty.is_const && (out_marked || out_named(&pname)) {
            let number = |q: &CParam| -> Option<Type> {
                if q.ty.pointers != 1
                    || q.ty.is_const
                    || !(out_marked || q.name.as_deref().is_some_and(out_named))
                {
                    return None;
                }
                match scalar(&q.ty.base, long_bits, &mut Vec::new()) {
                    Some(Ok(t @ (Type::Int { .. } | Type::Float { .. }))) if q.ty.base != "char" => Some(t),
                    _ => None,
                }
            };
            let mut group: Vec<(String, Type, String)> = Vec::new();
            let mut j = i;
            while j < n_params
                && let Some(t) = number(&sig.params[j])
            {
                group.push((
                    sig.params[j].name.clone().unwrap_or_default(),
                    t,
                    sig.params[j].ty.spelling(),
                ));
                j += 1;
            }
            if !group.is_empty()
                && let Some(cap) = sig.params.get(j).filter(|_| j < n_params)
                && cap.ty.pointers == 0
                && cap.name.as_deref().is_some_and(capacity_named)
                && let Some(Ok(cap_ty @ Type::Int { .. })) = scalar(&cap.ty.base, long_bits, &mut Vec::new())
            {
                let last = group.len() - 1;
                for (k, (name, item, shown)) in group.into_iter().enumerate() {
                    let mut param = Param::new(
                        name,
                        Type::List {
                            item: Box::new(item),
                            borrowed: false,
                        },
                        shown,
                    );
                    param.out = true;
                    if k == last {
                        param.length = Some(Length {
                            native: cap.ty.base.clone(),
                            ty: cap_ty.clone(),
                        });
                    }
                    params.push(param);
                }
                i = j + 1;
                continue;
            }
        }
        // `PacketMeta *out_meta` at the end: an out-parameter Python gets back.
        // Only trailing ones, so Python's arguments keep their positions, and only when
        // the name says so (or `antweft: out` is on the declaration): a plain `struct px *p` may
        // be read as well as written, and handing it zeroes would silently give wrong answers.
        // Numbers and `bool` too (`double *out_mean`): each comes back after the result.
        let out_value = |base: &str, warnings: &mut Vec<String>| -> Option<Type> {
            if base != "char"
                && !is_byte_pointee(base)
                && let Some(Ok(t @ (Type::Int { .. } | Type::Float { .. } | Type::Bool))) =
                    scalar(base, long_bits, warnings)
            {
                return Some(t);
            }
            match types.resolve(base, long_bits, warnings, &mut Vec::new()) {
                Some(Ok(t @ Type::Record(_))) => Some(t),
                _ => None,
            }
        };
        if p.ty.pointers == 1
            && !p.ty.is_const
            && (out_marked || out_named(&pname))
            && let Some(rec) = out_value(&p.ty.base, &mut warnings)
        {
            let trailing = sig.params[i + 1..n_params].iter().all(|q| {
                q.ty.pointers == 1
                    && !q.ty.is_const
                    && (out_marked || q.name.as_deref().is_some_and(out_named))
                    && out_value(&q.ty.base, &mut Vec::new()).is_some()
            });
            if trailing {
                let mut param = Param::new(pname, rec, shown);
                param.out = true;
                params.push(param);
                i += 1;
                continue;
            }
            return Err((
                format!("parameter `{pname}` is `{shown}`, an out-parameter before an input"),
                Some("put out-parameters last"),
            ));
        }
        let why = if p.ty.pointers == 1
            && !p.ty.is_const
            && (p.ty.base == "char" || is_byte_pointee(&p.ty.base))
        {
            (
                format!("parameter `{pname}` is `{shown}`, a buffer the function may write to"),
                Some(
                    "if the function only reads it, declare it `const`; if it writes text into it, name it \
                     `out_...`, follow it with its capacity (`size_t out_cap`) and put the pair last",
                ),
            )
        } else if is_bytes {
            (
                format!("parameter `{pname}` is `{shown}` with no length after it"),
                Some("follow it with its length, e.g. `const uint8_t *data, size_t len`"),
            )
        } else if p.ty.pointers == 1
            && !p.ty.is_const
            && matches!(
                types.resolve(&p.ty.base, long_bits, &mut Vec::new(), &mut Vec::new()),
                Some(Ok(Type::Record(_)))
            )
        {
            (
                format!(
                    "parameter `{pname}` is `{shown}`, a struct the function may read and change; Antweft can't tell if it's only an output"
                ),
                Some(
                    "for an output, put it last and name it `out` or `out_...` (or mark the declaration `/* antweft: out */`); for input, take `const T *`",
                ),
            )
        } else {
            (
                format!(
                    "parameter `{pname}` is `{shown}`, a pointer Antweft can't carry (an out-parameter, or an object of a type that isn't a class)"
                ),
                Some("for read-only data, take `const T *` (and its length for a list)"),
            )
        };
        return Err(why);
    }

    // The return value.
    let ret = &sig.ret;
    let (result, native_result) = if ret.pointers == 0 && ret.base == "void" {
        if status {
            warnings.push("`antweft: status` needs an `int` return; ignored".into());
        }
        (None, None)
    } else if ret.pointers == 0 {
        match scalar(&ret.base, long_bits, &mut warnings) {
            Some(Ok(ty)) => {
                if status
                    && ty
                        == (Type::Int {
                            signed: true,
                            bits: 32,
                        })
                {
                    (
                        Some(Type::Result {
                            ok: None,
                            err: Box::new(ty),
                        }),
                        Some(ret.base.clone()),
                    )
                } else {
                    if status {
                        warnings.push("`antweft: status` needs an `int` return; ignored".into());
                    }
                    (Some(ty), Some(ret.base.clone()))
                }
            }
            Some(Err(why)) => return Err((format!("returns {why}"), None)),
            None => match types.resolve(&ret.base, long_bits, &mut warnings, &mut Vec::new()) {
                Some(Ok(ty)) => (Some(ty), Some(ret.spelling())),
                Some(Err(why)) => return Err((format!("returns {why}"), None)),
                None => {
                    return Err((
                        format!(
                            "returns `{}`, which isn't a carried type or a struct/enum defined in this file or its header",
                            ret.spelling()
                        ),
                        None,
                    ));
                }
            },
        }
    } else if ret.pointers == 1
        && let Some(class) = types.class_of(&ret.base)
    {
        // Only a function that makes an object hands one over; any other `Counter *` may be
        // the object's own, and freeing it would be a double free.
        if !(owned || makes_object(&sig.name)) {
            return Err((
                format!(
                    "returns `{}`, which may belong to something else rather than to the caller",
                    ret.spelling()
                ),
                Some("if the caller must free it, mark the declaration `/* antweft: owned */`"),
            ));
        }
        (
            Some(Type::Option {
                some: Box::new(Type::Object {
                    name: class,
                    mutable: false,
                }),
            }),
            Some(ret.spelling()),
        )
    } else if ret.pointers == 1 && ret.base == "char" {
        (Some(Type::String), Some(ret.spelling()))
    } else if ret_bytes && result_len.is_some() {
        // A byte buffer and its length: copied into `bytes`; NULL is None.
        (
            Some(Type::Option {
                some: Box::new(Type::Bytes),
            }),
            Some(ret.spelling()),
        )
    } else if let (Some(item @ (Type::Record(_) | Type::Enum(_))), Some(_)) = (&ret_item, &result_len) {
        // `Point *f(..., size_t *out_len)`: an array of structs, not one optional struct.
        (
            Some(Type::List {
                item: Box::new(item.clone()),
                borrowed: false,
            }),
            Some(ret.spelling()),
        )
    } else if ret.pointers == 1
        && let Some(r) = types.resolve(&ret.base, long_bits, &mut warnings, &mut Vec::new())
    {
        match r {
            // A returned record pointer is copied; NULL becomes None. Freed only if `antweft: owned`.
            Ok(rec @ Type::Record(_)) => (Some(Type::Option { some: Box::new(rec) }), Some(ret.spelling())),
            Ok(_) => {
                return Err((
                    format!("returns `{}`, a pointer to an enum", ret.spelling()),
                    None,
                ));
            }
            Err(why) => return Err((format!("returns {why}"), None)),
        }
    } else if let (Some(item), Some(_)) = (&ret_item, &result_len) {
        (
            Some(Type::List {
                item: Box::new(item.clone()),
                borrowed: false,
            }),
            Some(ret.spelling()),
        )
    } else if ret.pointers == 1 && scalar(&ret.base, long_bits, &mut Vec::new()).is_some() {
        return Err((
            format!(
                "returns `{}` without its length: Antweft can't tell how many items it points to",
                ret.spelling()
            ),
            Some(
                "add a last parameter for the length, e.g. `double *evens(size_t n, size_t *out_len)`; \
                 mark the declaration `/* antweft: owned */` if the caller must free() the array",
            ),
        ));
    } else {
        return Err((
            format!(
                "returns `{}`, a pointer Antweft can't carry (an out-parameter, or an object of a type that isn't a class)",
                ret.spelling()
            ),
            Some("return text as `char *` or `const char *`"),
        ));
    };
    let touches_object = params.iter().any(|p| matches!(p.ty, Type::Object { .. }))
        || matches!(&result, Some(Type::Option { some }) if matches!(**some, Type::Object { .. }));
    let mut f = Function::new(sig.name.clone(), params, result, native_result, sig.line);
    if touches_object {
        // C promises nothing about two threads using one object: keep the GIL, so no other
        // Python thread can call into it at the same time.
        f.gil = antweft_core::Gil::Keep;
    }
    f.warnings = warnings;
    f.result_len = result_len;
    if owned {
        let record_ptr =
            matches!(&f.result, Some(Type::Option { some }) if matches!(**some, Type::Record(_)));
        let object_ptr =
            matches!(&f.result, Some(Type::Option { some }) if matches!(**some, Type::Object { .. }));
        if f.result == Some(Type::String) || f.result_len.is_some() || record_ptr {
            f.frees_result = true;
        } else if object_ptr {
            // An object is freed by its class's free function, when Python is done with it.
        } else {
            f.warnings.push(
                "`antweft: owned` only applies to a `char *`, array or struct pointer return; ignored".into(),
            );
        }
    }
    Ok(f)
}

/// Is `marker` in the original source around the declaration: the line above it, or any line
/// from its start to its name?
/// The comment directly above a declaration, as a docstring: `//` lines, or a `/* */` block
/// (with its ` * ` margins), without `antweft:` markers.
fn doc_of(original: &str, sig: &CSig) -> Option<String> {
    let lines: Vec<&str> = original.lines().collect();
    let mut above: Vec<&str> = lines[..sig.start_line.saturating_sub(1).min(lines.len())]
        .iter()
        .rev()
        .map(|l| l.trim())
        .take_while(|l| l.starts_with("//") || l.starts_with("/*") || l.starts_with('*') || l.ends_with("*/"))
        .collect();
    above.reverse();
    let cleaned: Vec<&str> = above
        .iter()
        .map(|l| {
            let l = l
                .strip_prefix("//")
                .map(|r| r.strip_prefix(' ').unwrap_or(r))
                .unwrap_or(l);
            let l = l
                .strip_prefix("/**")
                .or_else(|| l.strip_prefix("/*"))
                .unwrap_or(l);
            let l = l.strip_suffix("*/").unwrap_or(l).trim_end();
            let l = l.strip_prefix("* ").or_else(|| l.strip_prefix('*')).unwrap_or(l);
            l.trim_start()
        })
        .collect();
    antweft_core::doc_text(cleaned)
}

fn annotated(original: &str, sig: &CSig, marker: &str) -> bool {
    let lines: Vec<&str> = original.lines().collect();
    let has = |t: &str| t.contains("antweft:") && t.contains(marker);
    // The declaration's own lines, then the comment lines directly above it.
    let own = (sig.start_line.max(1)..=sig.line).any(|l| lines.get(l - 1).is_some_and(|t| has(t)));
    let above = lines[..sig.start_line.saturating_sub(1).min(lines.len())]
        .iter()
        .rev()
        .map(|l| l.trim())
        .take_while(|l| l.starts_with("//") || l.starts_with("/*") || l.starts_with('*') || l.ends_with("*/"))
        .any(has);
    own || above
}

/// A C type that is a class: a constructor returning `T *` and a free
/// function taking it.
struct CClass {
    canonical: String,
    name: String,
    /// `counter_`: stripped from method names.
    prefix: String,
    constructor: String,
    free: String,
    line: usize,
}

/// Names that make a new object the caller owns.
fn makes_object(name: &str) -> bool {
    ["_new", "_create", "_open", "_clone", "_copy", "_dup"]
        .iter()
        .any(|s| name.ends_with(s))
}

/// The classes among the exports: a type with both `<prefix>_free(T *)` (or `_destroy`,
/// `_delete`, `_release`) and a constructor `T *<prefix>_new(...)` (or `_create`, `_open`).
/// Without a free function Antweft couldn't release the object, so it isn't a class.
fn c_classes(exports: &[(&CSig, Option<&CSig>)], types: &CTypes) -> Vec<CClass> {
    let mut out: Vec<CClass> = Vec::new();
    for (d, _) in exports {
        let frees = ["_free", "_destroy", "_delete", "_release"]
            .iter()
            .any(|s| d.name.ends_with(s));
        if !(frees
            && d.ret.base == "void"
            && d.ret.pointers == 0
            && d.params.len() == 1
            && d.params[0].ty.pointers == 1)
        {
            continue;
        }
        let canonical = types.canonical(&d.params[0].ty.base);
        let prefix = d.name[..d.name.rfind('_').map_or(0, |i| i + 1)].to_string();
        let ctor = exports.iter().find(|(c, _)| {
            c.ret.pointers == 1
                && types.canonical(&c.ret.base) == canonical
                && c.name.starts_with(&prefix)
                && ["_new", "_create", "_open"].iter().any(|s| c.name.ends_with(s))
        });
        if let Some((c, _)) = ctor
            && !out.iter().any(|k| k.canonical == canonical)
        {
            out.push(CClass {
                name: types.python_name(&canonical),
                canonical,
                prefix,
                constructor: c.name.clone(),
                free: d.name.clone(),
                line: c.line,
            });
        }
    }
    out
}

/// The module's entry for a class, created on first use.
fn class_entry<'m>(m: &'m mut Module, k: &CClass) -> &'m mut Class {
    if let Some(i) = m.classes.iter().position(|c| c.name == k.name) {
        return &mut m.classes[i];
    }
    m.classes.push(Class {
        name: k.name.clone(),
        line: k.line,
        constructor: None,
        methods: Vec::new(),
        statics: Vec::new(),
        drop: Some(k.free.clone()),
        file: None,
    });
    m.classes.last_mut().expect("just pushed")
}

/// A C type by name, from preprocessed C (a cgo preamble and the headers it includes): a number
/// type, or a function pointer typedef without a context, which a Python callable can be passed
/// for. `None` if the name isn't defined there.
pub fn c_type_named(preprocessed: &str, name: &str, long_bits: u8) -> Option<Result<Type, String>> {
    let types = CTypes::collect(&[preprocessed]);
    if let Some(func) = types.funcs.get(name) {
        return Some(c_callback(func, &types, long_bits, false));
    }
    let mut ignored = Vec::new();
    match scalar(name, long_bits, &mut ignored) {
        Some(r) => Some(r),
        None => match types.resolve(name, long_bits, &mut ignored, &mut Vec::new()) {
            Some(Ok(t @ (Type::Int { .. } | Type::Float { .. } | Type::Bool))) => Some(Ok(t)),
            Some(Ok(_)) => Some(Err(format!(
                "`{name}`: only numbers and callbacks cross this way here"
            ))),
            Some(Err(e)) => Some(Err(e)),
            None => None,
        },
    }
}

/// Scan one C file (and its header, if any) into a module.
pub fn scan(module: &str, path: &Path, c: &CFile, header: Option<&CFile>, long_bits: u8) -> Module {
    scan_impl(module, path, c, header, long_bits, false)
}

/// A C++ file's C API: the `extern "C"` functions its header
/// declares, read as C sees the header. They're defined in the C++ file, which C can't read.
pub fn scan_api(module: &str, path: &Path, header: &CFile, long_bits: u8) -> Module {
    scan_impl(module, path, header, None, long_bits, true)
}

fn scan_impl(
    module: &str,
    path: &Path,
    c: &CFile,
    header: Option<&CFile>,
    long_bits: u8,
    declared: bool,
) -> Module {
    let (defs, mut unreadable) = functions(c.own, !declared);
    let decls = header.map(|h| functions(h.own, false));
    let exports: Vec<(&CSig, Option<&CSig>)> = match &decls {
        Some((decls, bad)) => {
            unreadable.extend(bad);
            // Declared in the header and defined in the .c (R3's rule).
            defs.values()
                .filter_map(|d| decls.get(&d.name).map(|h| (d, Some(h))))
                .collect()
        }
        None => defs.values().map(|d| (d, None)).collect(),
    };

    let mut types = CTypes::collect(&[c.own, header.map_or("", |h| h.own)]);
    let found = c_classes(&exports, &types);
    for k in &found {
        types.classes.insert(k.canonical.clone(), k.name.clone());
    }
    let mut m = Module {
        go_package: None,
        classes: Vec::new(),
        name: module.to_string(),
        lang: Lang::C,
        path: path.to_path_buf(),
        functions: Vec::new(),
        skipped: Vec::new(),
        cargo: None,
        go_mod: None,
        c_lib: None,
    };
    let has = |marker: &str, d: &CSig, h: Option<&CSig>| {
        annotated(c.original, d, marker)
            || h.zip(header)
                .is_some_and(|(h, hf)| annotated(hf.original, h, marker))
    };
    for (d, h) in exports {
        if has("skip", d, h) {
            continue;
        }
        // A class's free function is its drop, not an export.
        if found.iter().any(|k| k.free == d.name) {
            continue;
        }
        // A method: the first parameter is the object.
        // A method: named for the class (`buffer_push`), with the object first. Other functions
        // that take one (`total(const Buffer *a, ...)`) stay module functions.
        let method_of = d.params.first().filter(|p| p.ty.pointers == 1).and_then(|p| {
            let k = found
                .iter()
                .find(|k| k.canonical == types.canonical(&p.ty.base) && d.name.starts_with(&k.prefix))?;
            Some((
                k,
                if p.ty.is_const {
                    Receiver::Shared
                } else {
                    Receiver::Mut
                },
            ))
        });
        if let Some((k, receiver)) = method_of {
            let mut rest = d.clone();
            rest.params.remove(0);
            match map_arrays(
                &rest,
                &types,
                long_bits,
                has("owned", d, h),
                has("status", d, h),
                has("out", d, h),
                &array_specs_of(c.original, d, h.zip(header).map(|(h, hf)| (hf.original, h))),
            ) {
                Ok(mut f) => {
                    f.doc = doc_of(c.original, d)
                        .or_else(|| h.zip(header).and_then(|(h, hf)| doc_of(hf.original, h)));
                    f.native_name = Some(d.name.clone());
                    f.name = d
                        .name
                        .strip_prefix(&k.prefix)
                        .filter(|n| !n.is_empty())
                        .unwrap_or(&d.name)
                        .to_string();
                    f.gil = antweft_core::Gil::Keep; // see map(): C objects keep the GIL
                    class_entry(&mut m, k).methods.push(Method {
                        receiver,
                        function: f,
                    });
                }
                Err((reason, hint)) => m.skipped.push(Skipped {
                    name: format!("{}.{}", k.name, d.name),
                    line: d.line,
                    reason,
                    hint: hint.map(String::from),
                    file: None,
                }),
            }
            continue;
        }
        match map_arrays(
            d,
            &types,
            long_bits,
            has("owned", d, h),
            has("status", d, h),
            has("out", d, h),
            &array_specs_of(c.original, d, h.zip(header).map(|(h, hf)| (hf.original, h))),
        ) {
            Ok(mut f) => {
                f.apply_gil_marks(has("keep-gil", d, h), has("release-gil", d, h));
                f.doc = doc_of(c.original, d)
                    .or_else(|| h.zip(header).and_then(|(h, hf)| doc_of(hf.original, h)));
                // The constructor (`counter_new`), and other functions named for the class
                // (`counter_from_text`), which become its static functions.
                let made = match &f.result {
                    Some(Type::Option { some }) => match &**some {
                        Type::Object { name, .. } => found.iter().find(|k| k.name == *name),
                        _ => None,
                    },
                    _ => None,
                };
                let owner = made.or_else(|| found.iter().find(|k| d.name.starts_with(&k.prefix)));
                match owner {
                    Some(k) if d.name == k.constructor => {
                        // `Counter(...)`: it gives an object or fails, so NULL is an error.
                        f.result = Some(Type::Object {
                            name: k.name.clone(),
                            mutable: false,
                        });
                        class_entry(&mut m, k).constructor = Some(f);
                    }
                    Some(k) => {
                        f.native_name = Some(d.name.clone());
                        f.name = d
                            .name
                            .strip_prefix(&k.prefix)
                            .filter(|n| !n.is_empty())
                            .unwrap_or(&d.name)
                            .to_string();
                        class_entry(&mut m, k).statics.push(f);
                    }
                    None => m.functions.push(f),
                }
            }
            Err((reason, hint)) => m.skipped.push(Skipped {
                name: d.name.clone(),
                line: d.line,
                reason,
                hint: hint.map(String::from),
                file: None,
            }),
        }
    }
    for line in unreadable {
        m.skipped.push(Skipped {
            file: None,
            name: format!("(line {line})"),
            line,
            reason: "Antweft couldn't read this part of the file after preprocessing".into(),
            hint: Some("if a function here should be exported, please report it as an Antweft bug".into()),
        });
    }
    pair_buffer_destructors(&mut m, &defs);
    // A C++ header's free functions cross through generated `aw_cpp_fn_<name>` wrappers; Python
    // calls them by their own name.
    for f in &mut m.functions {
        if let Some(own) = f.name.strip_prefix("aw_cpp_fn_") {
            f.native_name = Some(f.name.clone());
            f.name = own.to_string();
        }
    }
    for s in &mut m.skipped {
        if let Some(own) = s.name.strip_prefix("aw_cpp_fn_") {
            s.name = own.to_string();
        }
    }
    m.functions.sort_by_key(|f| f.line);
    m.skipped.sort_by_key(|s| s.line);
    m
}

/// Does a parameter's name say it's an output? `out`, `out_meta`, `meta_out`, `result`.
/// A buffer's capacity parameter: `cap`, `capacity`, `size`, `len`, `max`, or a name ending in
/// one of those (`out_cap`, `buf_size`).
fn capacity_named(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    ["cap", "capacity", "size", "len", "max", "length"]
        .iter()
        .any(|w| n == *w || n.ends_with(&format!("_{w}")) || n.ends_with(w) && n.len() > w.len() + 2)
}

fn out_named(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n == "out" || n.starts_with("out_") || n.ends_with("_out") || n == "result" || n.starts_with("result_")
}

/// A function that returns a byte buffer (`uint8_t *f(..., size_t *out_len)`) is freed with the
/// library's own destructor when the file has exactly one: `void x(uint8_t *ptr)`, named like one
/// (`free`, `release`, `destroy`, `dispose`). Antweft calls it after copying the bytes, so the
/// library's own allocator frees them, and Python never holds the raw pointer.
fn pair_buffer_destructors(m: &mut Module, defs: &BTreeMap<String, CSig>) {
    let destructor_named = |n: &str| {
        ["free", "release", "destroy", "dispose"]
            .iter()
            .any(|w| n.contains(w))
    };
    let candidates: Vec<&CSig> = defs
        .values()
        .filter(|d| {
            d.ret.base == "void"
                && d.ret.pointers == 0
                && d.params.len() == 1
                && d.params[0].ty.pointers == 1
                && !d.params[0].ty.is_const
                && is_byte_pointee(&d.params[0].ty.base)
                && destructor_named(&d.name)
        })
        .collect();
    let [destructor] = candidates[..] else {
        return;
    };
    let mut users = Vec::new();
    for f in &mut m.functions {
        if matches!(&f.result, Some(Type::Option { some }) if **some == Type::Bytes) {
            f.free_with = Some(destructor.name.clone());
            users.push(f.name.clone());
        }
    }
    if users.is_empty() {
        return;
    }
    // Python never sees the raw pointer, so it has nothing to call the destructor with.
    m.skipped.retain(|k| k.name != destructor.name);
    m.functions.retain(|f| f.name != destructor.name);
    m.skipped.push(Skipped { file: None,        name: destructor.name.clone(),
        line: destructor.line,
        reason: format!(
            "it frees the buffers `{}` returns; Antweft calls it after copying them into `bytes`, so Python never holds the raw pointer",
            users.join("`, `")
        ),
        hint: None,
    });
}

/// The text of `antweft: array ...` comments on a declaration or the lines above it, in the
/// source file and its header.
fn array_specs_of(original: &str, d: &CSig, header: Option<(&str, &CSig)>) -> Result<Vec<ArraySpec>, String> {
    let mut specs = Vec::new();
    for (text, sig) in std::iter::once((original, d)).chain(header) {
        let lines: Vec<&str> = text.lines().collect();
        let mut picked: Vec<&str> = (sig.start_line.max(1)..=sig.line)
            .filter_map(|l| lines.get(l - 1).copied())
            .collect();
        picked.extend(
            lines[..sig.start_line.saturating_sub(1).min(lines.len())]
                .iter()
                .rev()
                .map(|l| l.trim())
                .take_while(|l| {
                    l.starts_with("//") || l.starts_with("/*") || l.starts_with('*') || l.ends_with("*/")
                }),
        );
        for l in picked {
            if let Some(at) = l.find("antweft: array") {
                let rest = &l[at + "antweft: array".len()..];
                let rest = rest.split("*/").next().unwrap_or(rest);
                for spec in parse_array_specs(rest)? {
                    if !specs.iter().any(|s: &ArraySpec| s.name == spec.name) {
                        specs.push(spec);
                    }
                }
            }
        }
    }
    Ok(specs)
}

/// [`map`] for a function with `antweft: array` arrays: the arrays and the sizes taken from them
/// are set aside, the rest of the signature is read as usual, and they're put back where they
/// were, so the C call is unchanged.
#[allow(clippy::too_many_arguments)]
fn map_arrays(
    sig: &CSig,
    types: &CTypes,
    long_bits: u8,
    owned: bool,
    status: bool,
    out_marked: bool,
    specs: &Result<Vec<ArraySpec>, String>,
) -> Result<Function, (String, Option<&'static str>)> {
    let specs = specs
        .as_ref()
        .map_err(|e| (format!("its `antweft: array` comment: {e}"), None))?;
    if specs.is_empty() {
        return map(sig, types, long_bits, owned, status, out_marked);
    }
    let index = |name: &str| sig.params.iter().position(|p| p.name.as_deref() == Some(name));
    let numeric = |ty: &CType| match scalar(&ty.base, long_bits, &mut Vec::new()) {
        Some(Ok(t @ (Type::Bool | Type::Int { .. } | Type::Float { .. }))) => Some(t),
        _ => None,
    };
    // Each parameter set aside: its index and its Param.
    let mut set_aside: BTreeMap<usize, Param> = BTreeMap::new();
    let mut result_dims = Vec::new();
    let mut result = None;
    for spec in specs {
        if spec.name == "return" {
            if sig.ret.pointers != 1 {
                return Err((
                    "`antweft: array return[...]` needs a pointer result, `T *`".into(),
                    None,
                ));
            }
            let item = numeric(&sig.ret).ok_or((
                format!(
                    "its result `{} *` isn't an array of numbers or bool",
                    sig.ret.base
                ),
                None,
            ))?;
            result = Some(Type::Array {
                item: Box::new(item),
                ndim: Some(spec.dims.len() as u8),
                mutable: false,
            });
            result_dims = spec.dims.clone();
            continue;
        }
        let i = index(&spec.name).ok_or((
            format!("`antweft: array` names `{}`, which isn't a parameter", spec.name),
            None,
        ))?;
        let p = &sig.params[i];
        if p.ty.pointers != 1 {
            return Err((
                format!(
                    "parameter `{}` is in `antweft: array` but isn't a pointer",
                    spec.name
                ),
                None,
            ));
        }
        let item = numeric(&p.ty).ok_or((
            format!(
                "parameter `{}`: `{} *` isn't an array of numbers or bool",
                spec.name, p.ty.base
            ),
            None,
        ))?;
        if p.ty.is_const && spec.mutable {
            return Err((
                format!("parameter `{}` is `const`, so it can't be `mut`", spec.name),
                None,
            ));
        }
        // Non-const pointers are written into: say so, so it's never a surprise.
        if !p.ty.is_const && !spec.mutable {
            return Err((
                format!(
                    "parameter `{}` isn't `const`, so the function may write into it",
                    spec.name
                ),
                Some(
                    "write `mut` before it in `antweft: array` to say it's written into, or make it `const`",
                ),
            ));
        }
        let mut param = Param::new(
            spec.name.clone(),
            Type::Array {
                item: Box::new(item),
                ndim: Some(spec.dims.len() as u8),
                mutable: spec.mutable,
            },
            format!("{}{} *", if p.ty.is_const { "const " } else { "" }, p.ty.base),
        );
        param.dims = spec.dims.clone();
        set_aside.insert(i, param);
    }
    // The sizes: filled from the arrays, or (for a result) passed or written by the function.
    let hide = |dim: &Dim,
                of: &str,
                axis: usize,
                set_aside: &mut BTreeMap<usize, Param>|
     -> Result<(), (String, Option<&'static str>)> {
        let Dim::Param(name) = dim else { return Ok(()) };
        let i = index(name).ok_or((
            format!("`antweft: array` names the size `{name}`, which isn't a parameter"),
            None,
        ))?;
        if set_aside
            .get(&i)
            .is_some_and(|p| matches!(p.ty, Type::Array { .. }))
        {
            return Err((format!("`{name}` is an array, not a size"), None));
        }
        let p = &sig.params[i];
        let int = match scalar(&p.ty.base, long_bits, &mut Vec::new()) {
            Some(Ok(t @ Type::Int { .. })) => t,
            _ => return Err((format!("the size `{name}` isn't an integer parameter"), None)),
        };
        match (p.ty.pointers, of) {
            (0, "return") => {} // a value Python passes
            (0, _) => {
                set_aside.entry(i).or_insert_with(|| {
                    let mut q = Param::new(name.clone(), int, p.ty.base.clone());
                    q.shape = Some(ShapeOf {
                        array: of.to_string(),
                        axis,
                    });
                    q
                });
            }
            (1, "return") if !p.ty.is_const => {
                let mut q = Param::new(name.clone(), int, format!("{} *", p.ty.base));
                q.shape = Some(ShapeOf {
                    array: "return".into(),
                    axis,
                });
                set_aside.insert(i, q);
            }
            _ => {
                return Err((
                    format!(
                        "the size `{name}` must be an integer (or, for a result, `size_t *` the function fills)"
                    ),
                    None,
                ));
            }
        }
        Ok(())
    };
    for spec in specs.iter().filter(|s| s.name != "return") {
        for (axis, d) in spec.dims.iter().enumerate() {
            hide(d, &spec.name, axis, &mut set_aside)?;
        }
    }
    for (axis, d) in result_dims.iter().enumerate() {
        hide(d, "return", axis, &mut set_aside)?;
    }
    // The rest, read as usual.
    let mut rest = sig.clone();
    rest.params = sig
        .params
        .iter()
        .enumerate()
        .filter(|(i, _)| !set_aside.contains_key(i))
        .map(|(_, p)| p.clone())
        .collect();
    if result.is_some() {
        rest.ret = CType {
            base: "void".into(),
            is_const: false,
            pointers: 0,
            array: false,
            sizes: Vec::new(),
            function: false,
        };
    }
    let mut f = map(&rest, types, long_bits, false, status, out_marked)?;
    // Back in C order. A pointer + length pair read as one parameter takes two C slots, and a
    // returned array's `size_t *out_len` isn't a parameter at all.
    let mut params = f.params.clone().into_iter().peekable();
    let mut all = Vec::new();
    let mut i = 0;
    while i < sig.params.len() {
        if let Some(p) = set_aside.remove(&i) {
            all.push(p);
            i += 1;
            continue;
        }
        match params.next() {
            Some(p) => {
                i += if p.length.is_some() { 2 } else { 1 };
                all.push(p);
            }
            None => i += 1,
        }
    }
    all.extend(params);
    f.params = all;
    if let Some(r) = result {
        f.result = Some(r);
        f.native_result = Some(format!("{} *", sig.ret.base));
        f.result_dims = result_dims;
        f.frees_result = owned;
        if !owned {
            f.warnings.push(
                "its array result is copied, as it isn't marked `antweft: owned` (which frees it instead)"
                    .into(),
            );
        }
    }
    f.gil = antweft_core::Gil::for_params(&f.params);
    Ok(f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use antweft_core::{Gil, Receiver};

    fn scan_src(src: &str) -> Module {
        scan(
            "m",
            Path::new("m.c"),
            &CFile {
                own: src,
                original: src,
            },
            None,
            64,
        )
    }

    fn sig(m: &Module, name: &str) -> String {
        m.functions
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("{name} not exported: {:?}", m.skipped))
            .python_signature()
    }

    fn skip(m: &Module, name: &str) -> String {
        let s = m
            .skipped
            .iter()
            .find(|s| s.name == name)
            .unwrap_or_else(|| panic!("{name} not skipped"));
        format!(
            "{}{}",
            s.reason,
            s.hint.as_deref().map(|h| format!(" | {h}")).unwrap_or_default()
        )
    }

    #[test]
    fn line_markers_keep_only_own_lines_at_their_lines() {
        let pp = "# 1 \"/p/m.c\"\n# 1 \"/usr/include/stdint.h\" 1 3\ntypedef long int64_t;\n# 3 \"/p/m.c\" 2\n\nint64_t add(int64_t a,\n  int64_t b) { return a + b; }\n";
        let own = own_lines(pp, |p| p == "/p/m.c");
        assert_eq!(
            own,
            "\n\n\nint64_t add(int64_t a,\n  int64_t b) { return a + b; }"
        );
        assert_eq!(
            line_marker(r#"# 7 "C:\\Users\\me\\m.c" 2"#),
            Some((7, r"C:\Users\me\m.c".to_string()))
        );
        assert_eq!(line_marker("#pragma once"), None);
    }

    #[test]
    fn annotated_arrays_hide_their_sizes() {
        let m = scan_src(
            "// antweft: array img[h][w][3], mut out[h][w]\n\
             void f(const uint8_t *img, size_t h, size_t w, float *out, double k) {}\n\
             // antweft: array return[h][count]\n\
             /* antweft: owned */\n\
             int32_t *g(size_t h, size_t *count) { return 0; }\n\
             // antweft: array xs[n]\n\
             void writes(float *xs, size_t n) {}\n\
             // antweft: array ys[n]\n\
             void missing(const float *xs, size_t n) {}\n\
             // antweft: array xs[q]\n\
             void nosize(const float *xs, size_t n) {}\n",
        );
        let sigs: Vec<String> = m.functions.iter().map(|f| f.python_signature()).collect();
        assert_eq!(
            sigs,
            vec![
                "f(img: NDArray[uint8, (h, w, 3)], out: NDArray[float32, (h, w)], k: float) -> None",
                "g(h: int) -> NDArray[int32, (h, count)]",
            ]
        );
        let f = &m.functions[0];
        assert_eq!(f.params.len(), 5, "every C parameter stays, in order");
        assert_eq!(
            f.params[1].shape,
            Some(ShapeOf {
                array: "img".into(),
                axis: 0
            })
        );
        assert_eq!(
            f.params[2].shape,
            Some(ShapeOf {
                array: "img".into(),
                axis: 1
            })
        );
        assert!(m.functions[1].frees_result);
        assert_eq!(
            m.functions[1].params[1].shape,
            Some(ShapeOf {
                array: "return".into(),
                axis: 1
            })
        );
        let why: Vec<&str> = m.skipped.iter().map(|s| s.reason.as_str()).collect();
        assert!(
            why[0].contains("isn't `const`, so the function may write into it"),
            "{why:?}"
        );
        assert!(why[1].contains("names `ys`, which isn't a parameter"), "{why:?}");
        assert!(
            why[2].contains("the size `q`, which isn't a parameter"),
            "{why:?}"
        );
    }

    #[test]
    fn scalars_and_statics() {
        let m = scan_src(
            "#include <x.h>\nint64_t add(int64_t a, int64_t b) { return a + b; }\n\
             static int hidden(void) { return 1; }\n\
             unsigned long long big(unsigned int x, short y, bool z) { return 0; }\n\
             double mean(float a, double b) { return 0; }\nvoid tick(void) {}\n\
             size_t width(signed char c, unsigned char u) { return 0; }\nint main(void) { return 0; }\n",
        );
        assert_eq!(sig(&m, "add"), "add(a: int, b: int) -> int");
        assert_eq!(sig(&m, "big"), "big(x: int, y: int, z: bool) -> int");
        assert_eq!(sig(&m, "mean"), "mean(a: float, b: float) -> float");
        assert_eq!(sig(&m, "tick"), "tick() -> None");
        assert_eq!(sig(&m, "width"), "width(c: int, u: int) -> int");
        assert!(!m.functions.iter().any(|f| f.name == "hidden"));
        assert!(skip(&m, "main").contains("entry point"));
        assert_eq!(m.functions[0].line, 2);
    }

    #[test]
    fn text_and_bytes() {
        let m = scan_src(
            "int count(const char *s) { return 0; }\n\
             uint64_t sum(const uint8_t *data, size_t len) { return 0; }\n\
             int hash(const void *buf, int n) { return 0; }\n\
             int find(const char *haystack, size_t haystack_len, const char *needle) { return 0; }\n\
             int flags(const char *s, int mode) { return 0; }\n\
             const char *name(void) { return \"x\"; }\n",
        );
        assert_eq!(sig(&m, "count"), "count(s: str) -> int");
        assert_eq!(sig(&m, "sum"), "sum(data: bytes) -> int");
        assert_eq!(sig(&m, "hash"), "hash(buf: bytes) -> int");
        assert_eq!(sig(&m, "find"), "find(haystack: str, needle: str) -> int");
        assert_eq!(
            sig(&m, "flags"),
            "flags(s: str, mode: int) -> int",
            "`mode` isn't a length"
        );
        assert_eq!(sig(&m, "name"), "name() -> str");
        let f = m.functions.iter().find(|f| f.name == "hash").unwrap();
        assert_eq!(f.params[0].length.as_ref().unwrap().native, "int");
        assert!(
            m.functions.iter().find(|f| f.name == "find").unwrap().params[1]
                .length
                .is_none()
        );
    }

    #[test]
    fn skips_with_reasons() {
        let m = scan_src(
            "struct point { int x; };\nint area(struct point *p) { return 0; }\n\
             int fmt(const char *f, ...) { return 0; }\nvoid fill(char *out) {}\n\
             int raw(const uint8_t *data) { return 0; }\nint each(void (*cb)(int)) { return 0; }\n\
             char letter(char c) { return c; }\nint sum(int xs[], int n) { return 0; }\n",
        );
        assert!(skip(&m, "area").contains("`struct point *`, a struct the function may read and change"));
        assert!(skip(&m, "fmt").contains("variable arguments"));
        assert!(skip(&m, "fill").contains("declare it `const`"));
        assert!(skip(&m, "raw").contains("no length after it"));
        // A callback without a context is built now.
        assert_eq!(sig(&m, "each"), "each(cb: Callable[[int], None] | None) -> int");
        assert!(skip(&m, "letter").contains("plain `char`"));
        assert!(skip(&m, "sum").contains("is an array"));
    }

    #[test]
    fn lists_records_and_enums() {
        let m = scan_src(
            "#include <stdint.h>
typedef struct { double x, y; } Point;
struct box { Point lo; Point hi; int32_t id; };
typedef struct box Box;
enum color { RED, GREEN = 5, BLUE };
typedef enum { MINUS = -1, ZERO, PLUS, BIG = 0x10, OCT = 010 } Sign;
double total(const double *xs, size_t n) { return 0; }
int64_t count(const int32_t *v, size_t len) { return 0; }
double norm(Point p) { return 0; }
double norm_ptr(const Point *p) { return 0; }
Point centroid(const Point *pts, size_t count) { Point r = {0}; return r; }
double area(struct box b) { return 0; }
Box grow(Box b, double by) { return b; }
enum color paint(enum color c, Sign s) { return c; }
const Point *find(const Box *b) { return 0; }
",
        );
        assert!(m.skipped.is_empty(), "{:?}", m.skipped);
        assert_eq!(sig(&m, "total"), "total(xs: list[float]) -> float");
        assert_eq!(sig(&m, "count"), "count(v: list[int]) -> int");
        assert_eq!(sig(&m, "norm"), "norm(p: Point) -> float");
        assert_eq!(sig(&m, "norm_ptr"), "norm_ptr(p: Point) -> float");
        assert_eq!(sig(&m, "centroid"), "centroid(pts: list[Point]) -> Point");
        assert_eq!(sig(&m, "area"), "area(b: box) -> float");
        assert_eq!(sig(&m, "grow"), "grow(b: box, by: float) -> box");
        assert_eq!(sig(&m, "paint"), "paint(c: color, s: Sign) -> color");
        assert_eq!(sig(&m, "find"), "find(b: box) -> Point | None");
        let total = m.functions.iter().find(|f| f.name == "total").unwrap();
        assert!(matches!(&total.params[0].ty, Type::List { borrowed: true, .. }));
        assert_eq!(total.params[0].length.as_ref().unwrap().native, "size_t");
        let paint = m.functions.iter().find(|f| f.name == "paint").unwrap();
        let Type::Enum(color) = &paint.params[0].ty else {
            panic!()
        };
        assert_eq!(
            color.variants.iter().map(|v| v.value).collect::<Vec<_>>(),
            vec![0, 5, 6]
        );
        let Type::Enum(sign) = &paint.params[1].ty else {
            panic!()
        };
        assert_eq!(
            sign.variants.iter().map(|v| v.value).collect::<Vec<_>>(),
            vec![-1, 0, 1, 16, 8]
        );
        let area = m.functions.iter().find(|f| f.name == "area").unwrap();
        let Type::Record(b) = &area.params[0].ty else {
            panic!()
        };
        let fields: Vec<(String, String)> =
            b.fields.iter().map(|f| (f.name.clone(), f.ty.python())).collect();
        assert_eq!(
            fields,
            vec![
                ("lo".into(), "Point".into()),
                ("hi".into(), "Point".into()),
                ("id".into(), "int".into())
            ]
        );
        assert_eq!(b.line, 3);
    }

    #[test]
    fn records_and_enums_that_cant_cross_say_why() {
        let m = scan_src(
            "#include <stdint.h>
struct named { const char *name; };
struct pt { int x; };
struct grid { struct pt cells[2][2]; };
struct vt { int (*run)(int); int (*stop)(void); };
struct node { struct node *next; };
enum weird { A = 1 << 2 };
struct empty { };
int a(struct named n) { return 0; }
int b(struct grid g) { return 0; }
int c(struct node n) { return 0; }
int d(enum weird w) { return 0; }
int e(struct other o) { return 0; }
double *f(int n) { return 0; }
int g(const double *xs) { return 0; }
int h(struct empty e) { return 0; }
struct vt j(void) { struct vt v = {0}; return v; }
",
        );
        assert!(m.functions.is_empty(), "{:?}", m.functions);
        assert!(
            skip(&m, "a").contains("field `name` is a pointer (`const char *`)"),
            "{}",
            skip(&m, "a")
        );
        assert!(
            skip(&m, "b").contains(
                "field `cells` is a multi-dimensional array of `struct pt`; only arrays of numbers"
            ),
            "{}",
            skip(&m, "b")
        );
        assert!(
            skip(&m, "j").contains("holds function pointers (`run`, `stop`) Python can't call"),
            "{}",
            skip(&m, "j")
        );
        assert!(skip(&m, "c").contains("field `next` is a pointer"));
        assert!(skip(&m, "d").contains("the value of `A` (`1 << 2`) isn't a plain integer"));
        assert!(
            skip(&m, "e")
                .contains("`struct other`, which isn't a carried type or a struct/enum defined in this file")
        );
        assert!(skip(&m, "f").contains("returns `double *` without its length"));
        assert!(skip(&m, "g").contains("`const double *` with no length after it"));
        assert!(skip(&m, "h").contains("has no fields"));
    }

    #[test]
    fn array_sizes_and_capacity_names() {
        assert_eq!(array_size("8"), Some(8));
        assert_eq!(array_size("(0x10)"), Some(16));
        assert_eq!(array_size("4u"), Some(4));
        assert_eq!(array_size("N * 2"), None);
        assert!(capacity_named("out_cap") && capacity_named("cap") && capacity_named("bufsize"));
        assert!(!capacity_named("flags") && !capacity_named("count_of"));
    }

    #[test]
    fn returned_arrays_with_a_length_parameter() {
        let m = scan_src(
            "#include <stdint.h>\n#include <stdlib.h>\n\
             double *evens(size_t n, size_t *out_len) { return 0; }\n\
             /* antweft: owned */\nint32_t *squares(const int32_t *xs, size_t n, size_t *count) { return 0; }\n\
             int64_t *noisy(int64_t *len) { return 0; }\n",
        );
        assert_eq!(sig(&m, "evens"), "evens(n: int) -> list[float]");
        assert_eq!(sig(&m, "squares"), "squares(xs: list[int]) -> list[int]");
        assert_eq!(sig(&m, "noisy"), "noisy() -> list[int]");
        let evens = m.functions.iter().find(|f| f.name == "evens").unwrap();
        assert_eq!(evens.result_len.as_ref().unwrap().native, "size_t");
        assert!(!evens.frees_result);
        let squares = m.functions.iter().find(|f| f.name == "squares").unwrap();
        assert!(squares.frees_result, "owned");
        assert_eq!(
            squares.params.len(),
            1,
            "the length parameters aren't Python parameters"
        );
    }

    #[test]
    fn records_can_come_from_the_header() {
        let c = "#include \"geo.h\"\ndouble norm(Point p) { return 0; }\n";
        let h = "typedef struct { double x; double y; } Point;\ndouble norm(Point p);\n";
        let m = scan(
            "geo",
            Path::new("geo.c"),
            &CFile { own: c, original: c },
            Some(&CFile { own: h, original: h }),
            64,
        );
        assert_eq!(sig(&m, "norm"), "norm(p: Point) -> float");
    }

    #[test]
    fn gil_annotations_from_the_c_file_and_the_header() {
        let c = "#include \"sim.h\"\n\
                 /* antweft: release-gil */\ndouble simulate(long long steps) { return 0; }\n\
                 double total(const double *xs, size_t n) { return 0; }\n\
                 /* antweft: owned */\n/* antweft: keep-gil */\nchar *label(const char *s) { return 0; }\n";
        let h = "double simulate(long long steps);\n\
                 // antweft: keep-gil\ndouble total(const double *xs, size_t n);\n\
                 char *label(const char *s);\n";
        let m = scan(
            "sim",
            Path::new("sim.c"),
            &CFile { own: c, original: c },
            Some(&CFile { own: h, original: h }),
            64,
        );
        let f = |n: &str| m.functions.iter().find(|f| f.name == n).unwrap();
        assert_eq!(f("simulate").gil, Gil::Release);
        assert_eq!(
            f("total").gil_text(),
            "keeps the GIL (antweft: keep-gil)",
            "from the header"
        );
        assert_eq!(
            f("label").gil,
            Gil::Keep,
            "on its own line, below another annotation"
        );
        assert!(f("label").frees_result, "the annotation above it still counts");
    }

    #[test]
    fn opaque_types_with_new_and_free_are_classes() {
        let src = "typedef struct buffer Buffer;\n\
                   Buffer *buffer_new(size_t cap) { return 0; }\n\
                   void buffer_free(Buffer *b) {}\n\
                   size_t buffer_push(Buffer *b, double x) { return 0; }\n\
                   double buffer_sum(const Buffer *b) { return 0; }\n\
                   Buffer *buffer_clone(const Buffer *b) { return 0; }\n\
                   Buffer *buffer_peek(Buffer *b) { return 0; }\n\
                   /* antweft: owned */\nBuffer *buffer_parse(const char *s) { return 0; }\n\
                   double total(const Buffer *a, const Buffer *b) { return 0; }\n\
                   typedef struct handle Handle;\n\
                   Handle *handle_new(void) { return 0; }\n\
                   int handle_get(Handle *h) { return 0; }\n";
        let m = scan_src(src);
        assert_eq!(m.classes.len(), 1, "no free function, no class: {:?}", m.classes);
        let c = &m.classes[0];
        assert_eq!(
            (c.name.as_str(), c.drop.as_deref()),
            ("Buffer", Some("buffer_free"))
        );
        assert_eq!(
            c.constructor.as_ref().map(|f| f.python_signature()).as_deref(),
            Some("buffer_new(cap: int) -> Buffer")
        );
        let methods: Vec<(Receiver, String, Option<String>)> = c
            .methods
            .iter()
            .map(|m| {
                (
                    m.receiver,
                    m.function.python_signature(),
                    m.function.native_name.clone(),
                )
            })
            .collect();
        assert_eq!(
            methods,
            // In name order, as C exports always are.
            vec![
                (
                    Receiver::Shared,
                    "clone() -> Buffer | None".into(),
                    Some("buffer_clone".into())
                ),
                (
                    Receiver::Mut,
                    "push(x: float) -> int".into(),
                    Some("buffer_push".into())
                ),
                (
                    Receiver::Shared,
                    "sum() -> float".into(),
                    Some("buffer_sum".into())
                ),
            ]
        );
        assert_eq!(
            c.statics.iter().map(|f| f.python_signature()).collect::<Vec<_>>(),
            vec!["parse(s: str) -> Buffer | None"]
        );
        assert!(
            c.methods.iter().all(|m| m.function.gil == Gil::Keep),
            "C objects keep the GIL"
        );
        assert_eq!(sig(&m, "total"), "total(a: Buffer, b: Buffer) -> float");
        let why: Vec<(String, String)> = m
            .skipped
            .iter()
            .map(|s| (s.name.clone(), s.reason.clone()))
            .collect();
        assert!(
            why.iter()
                .any(|(n, r)| n == "Buffer.buffer_peek" && r.contains("may belong to something else")),
            "{why:?}"
        );
        assert!(
            !why.iter().any(|(n, _)| n.contains("buffer_free")),
            "the free function is the drop, not an export"
        );
    }

    #[test]
    fn long_is_carried_with_a_warning() {
        let m = scan(
            "m",
            Path::new("m.c"),
            &CFile {
                own: "long f(unsigned long x) { return 0; }\n",
                original: "",
            },
            None,
            32,
        );
        let f = &m.functions[0];
        assert_eq!(
            f.params[0].ty,
            Type::Int {
                signed: false,
                bits: 32
            }
        );
        assert_eq!(
            f.warnings.len(),
            2,
            "one per spelling: `long` and `unsigned long`"
        );
        assert!(
            f.warnings[0].contains("prefer `uint64_t` or `uint32_t`"),
            "{:?}",
            f.warnings
        );
    }

    #[test]
    fn annotations() {
        let src = "// antweft: skip\nint internal(void) { return 0; }\n\
                   char * /* antweft: owned */ make(void) { return 0; }\n\
                   /* antweft: status */\nint save(const char *path) { return 0; }\n\
                   char *borrowed(void) { return 0; }\n";
        let m = scan_src(src);
        assert!(!m.functions.iter().any(|f| f.name == "internal"));
        assert!(!m.skipped.iter().any(|s| s.name == "internal"));
        let make = m.functions.iter().find(|f| f.name == "make").unwrap();
        assert!(make.frees_result);
        assert!(
            !m.functions
                .iter()
                .find(|f| f.name == "borrowed")
                .unwrap()
                .frees_result
        );
        assert_eq!(
            sig(&m, "save"),
            "save(path: str) -> None, raises antweft.NativeError"
        );
    }

    #[test]
    fn a_header_narrows_the_exports() {
        let c = "int api(int x) { return helper(x); }\nint helper(int x) { return x; }\n";
        let h = "int api(int x);\n";
        let m = scan(
            "m",
            Path::new("m.c"),
            &CFile { own: c, original: c },
            Some(&CFile { own: h, original: h }),
            64,
        );
        let names: Vec<_> = m.functions.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, vec!["api"]);
    }

    #[test]
    fn callbacks() {
        let m = scan_src(
            "typedef struct { double x, y; } Pt;\n\
             typedef int64_t (*map_fn)(int64_t x, void *ctx);\n\
             void apply(const int64_t *xs, size_t n, int64_t *out, map_fn f, void *ctx) {}\n\
             int64_t sum_with(int64_t a, int64_t (*f)(int64_t x, void *ctx), void *ctx) { return 0; }\n\
             void each_word(const char *s, void (*f)(const char *w, void *ctx), void *ctx) {}\n\
             Pt moved(Pt p, Pt (*f)(Pt p, void *ctx), void *ctx) { return p; }\n\
             void nostate(int (*f)(int)) {}\n\
             void noctx(int (*f)(int, void *)) {}\n\
             void strings(const char *(*f)(void *ctx), void *ctx) {}\n\
             static int (*g_hook)(int);\n\
             int keep(int (*hook)(int)) { int (*local)(int) = hook; g_hook = hook; return local != 0; }\n\
             int local_only(int (*hook)(int)) { int (*mine)(int); mine = hook; return mine != 0; }\n",
        );
        assert_eq!(
            sig(&m, "sum_with"),
            "sum_with(a: int, f: Callable[[int], int]) -> int"
        );
        assert_eq!(
            sig(&m, "each_word"),
            "each_word(s: str, f: Callable[[str], None]) -> None"
        );
        assert_eq!(sig(&m, "moved"), "moved(p: Pt, f: Callable[[Pt], Pt]) -> Pt");
        // Without a context: a bare callback, `None` allowed; kept when the
        // body stores it in a file-scope variable, not when it only goes to a local.
        let style = |name: &str| m.functions.iter().find(|f| f.name == name).unwrap().params[0].callback;
        assert_eq!(
            sig(&m, "nostate"),
            "nostate(f: Callable[[int], int] | None) -> None"
        );
        assert_eq!(style("nostate"), CallbackStyle::Bare { nullable: true });
        assert_eq!(style("keep"), CallbackStyle::Kept { line: 11 });
        assert_eq!(style("local_only"), CallbackStyle::Bare { nullable: true });
        assert!(skip(&m, "noctx").contains("`void *`"), "{}", skip(&m, "noctx"));
        assert!(
            skip(&m, "strings").contains("can't return a pointer"),
            "{}",
            skip(&m, "strings")
        );
        // `apply` has an out-pointer (skipped for that); the typedef'd callback itself is recognised:
        assert!(!skip(&m, "apply").contains("callback"), "{}", skip(&m, "apply"));
        let typed = scan_src(
            "typedef int64_t (*map_fn)(int64_t x, void *ctx);\nint64_t twice(int64_t a, map_fn f, void *ctx) { return 0; }\n",
        );
        assert_eq!(
            sig(&typed, "twice"),
            "twice(a: int, f: Callable[[int], int]) -> int"
        );
    }
}
