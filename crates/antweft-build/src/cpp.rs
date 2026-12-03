//! C++ classes as Python classes. A `class` in a C++ file's header with a public constructor and
//! public methods whose types are C types (numbers, `bool`, pointers to them, `const char *`)
//! gets generated `extern "C"` functions in the usual C object shape (`<snake>_new`,
//! `<snake>_free`, `<snake>_<method>(T *self, ...)`). The C scanner reads those as a class, and
//! the functions are built into the C++ file's own library. C++ exceptions stop at them.

use std::fmt::Write;

/// One public member function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CppMethod {
    pub name: String,
    pub ret: CppType,
    /// (type, parameter name)
    pub params: Vec<(CppType, String)>,
    pub is_const: bool,
    /// A static member function: `Class.name(...)` in Python, no object.
    pub is_static: bool,
    pub line: usize,
    pub doc: Vec<String>,
}

/// A parameter or result type as it crosses: each has a C shape the C scanner reads, and the
/// generated C++ converts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CppType {
    /// Nothing (a `void` result).
    Void,
    /// A C type (`int64_t`, `const float *`), or a `const T&` of a number, passed by value.
    C(String),
    /// `std::string`, `const std::string&` or `std::string_view`: a Python str.
    Str,
    /// `std::vector<T>` (or `const std::vector<T>&`) of a number type: a Python list.
    Vec(String),
    /// The class itself: a `const T&` parameter (an object Python passes) or a `T` result (a new
    /// object, copied).
    Object,
}

impl CppType {
    /// What C++ code wrote, as it crosses; `None` when it doesn't (yet).
    fn parse(t: &str) -> Option<CppType> {
        let t = t
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .replace(" &", "&")
            .replace(" >", ">");
        if t.is_empty() || t == "void" {
            return Some(CppType::Void);
        }
        if t.contains("&&") {
            return None;
        }
        let by_ref = t.ends_with('&');
        let is_const = t.starts_with("const ");
        let base = t
            .trim_end_matches('&')
            .trim_start_matches("const ")
            .trim()
            .to_string();
        let plain = base.trim_start_matches("std::");
        if plain == "string" || plain == "string_view" {
            // A non-const reference would be an output Python can't see.
            return (!by_ref || is_const).then_some(CppType::Str);
        }
        if let Some(inner) = plain.strip_prefix("vector<").and_then(|r| r.strip_suffix('>')) {
            let inner = inner.trim();
            return (c_type_ok(inner)
                && !inner.contains('*')
                && inner != "void"
                && inner != "bool"
                && (!by_ref || is_const))
                .then(|| CppType::Vec(inner.to_string()));
        }
        if by_ref {
            // `const int64_t&`: the value; a non-const reference is an output, not crossing yet.
            return (is_const && c_type_ok(&base) && !base.contains('*')).then_some(CppType::C(base));
        }
        c_type_ok(&t).then_some(CppType::C(t))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CppClass {
    pub name: String,
    /// `antweft_ai::VectorIndex`.
    pub qualified: String,
    pub line: usize,
    pub doc: Vec<String>,
    pub constructor: Option<CppMethod>,
    pub methods: Vec<CppMethod>,
    /// Public members that can't cross, with why: (name, line, reason).
    pub skipped: Vec<(String, usize, String)>,
}

impl CppClass {
    /// `VectorIndex` → `vector_index`: the C functions' prefix.
    pub fn prefix(&self) -> String {
        let mut s = String::new();
        for (i, c) in self.name.chars().enumerate() {
            if c.is_uppercase() {
                if i > 0 && !s.ends_with('_') {
                    s.push('_');
                }
                s.extend(c.to_lowercase());
            } else {
                s.push(c);
            }
        }
        s
    }

    fn opaque(&self) -> String {
        format!("aw_cls_{}", self.name)
    }
}

/// `text` with comments blanked out (line breaks kept), and each line's comment text.
fn strip_comments(text: &str) -> (String, Vec<String>) {
    let mut out = String::with_capacity(text.len());
    let mut comments = vec![String::new(); text.lines().count() + 1];
    let b: Vec<char> = text.chars().collect();
    let (mut i, mut line) = (0, 0);
    while i < b.len() {
        if b[i] == '/' && b.get(i + 1) == Some(&'/') {
            let mut c = String::new();
            while i < b.len() && b[i] != '\n' {
                c.push(b[i]);
                out.push(' ');
                i += 1;
            }
            comments[line] = c;
        } else if b[i] == '/' && b.get(i + 1) == Some(&'*') {
            let mut c = String::new();
            while i < b.len() && !(b[i] == '*' && b.get(i + 1) == Some(&'/')) {
                if b[i] == '\n' {
                    comments[line] = std::mem::take(&mut c);
                    line += 1;
                    out.push('\n');
                } else {
                    c.push(b[i]);
                    out.push(' ');
                }
                i += 1;
            }
            comments[line] = c;
            out.push_str("  ");
            i += 2;
        } else if b[i] == '"' || b[i] == '\'' {
            let q = b[i];
            out.push(b[i]);
            i += 1;
            while i < b.len() && b[i] != q {
                if b[i] == '\\' {
                    out.push(b[i]);
                    i += 1;
                }
                if i < b.len() {
                    out.push(b[i]);
                    i += 1;
                }
            }
            if i < b.len() {
                out.push(b[i]);
                i += 1;
            }
        } else {
            if b[i] == '\n' {
                line += 1;
            }
            out.push(b[i]);
            i += 1;
        }
    }
    (out, comments)
}

/// The doc comment lines directly above `line` (1-based).
fn doc_above(original: &[&str], line: usize) -> Vec<String> {
    let mut doc = Vec::new();
    let mut l = line.saturating_sub(1);
    while l > 0 {
        let t = original[l - 1].trim();
        if t.starts_with("//") || t.starts_with("/*") || t.starts_with('*') || t.ends_with("*/") {
            doc.push(t.to_string());
            l -= 1;
        } else {
            break;
        }
    }
    doc.reverse();
    doc
}

const C_WORDS: &[&str] = &[
    "const",
    "unsigned",
    "signed",
    "char",
    "short",
    "int",
    "long",
    "float",
    "double",
    "bool",
    "void",
    "size_t",
    "ptrdiff_t",
    "intptr_t",
    "uintptr_t",
    "int8_t",
    "int16_t",
    "int32_t",
    "int64_t",
    "uint8_t",
    "uint16_t",
    "uint32_t",
    "uint64_t",
];

/// Is this type written only with C's words and `*`?
fn c_type_ok(t: &str) -> bool {
    !t.is_empty()
        && t.replace('*', " * ")
            .split_whitespace()
            .all(|w| w == "*" || C_WORDS.contains(&w))
}

fn split_top(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut d, mut start) = (0, 0);
    for (i, c) in s.char_indices() {
        match c {
            '(' | '<' | '[' | '{' => d += 1,
            ')' | '>' | ']' | '}' => d -= 1,
            ',' if d == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    if !s[start..].trim().is_empty() {
        out.push(&s[start..]);
    }
    out
}

/// The header as C reads it: classes, templates and `namespace` lines blanked out, every
/// line and column where it was, so a C++ header needn't guard them with `#ifdef __cplusplus`
/// for its `extern "C"` functions to be found.
pub fn c_view(header: &str) -> String {
    let (code, _) = strip_comments(header);
    let chars: Vec<char> = code.chars().collect();
    let mut out: Vec<char> = header.chars().collect();
    if out.len() != chars.len() {
        return header.to_string(); // only ASCII-safe offsets are trusted; read it as it is
    }
    let blank = |out: &mut Vec<char>, from: usize, to: usize| {
        for c in out.iter_mut().take(to.min(chars.len())).skip(from) {
            if *c != '\n' {
                *c = ' ';
            }
        }
    };
    // The end of a brace block starting at `open` (index of its `{`): just past its `}`.
    let close_of = |open: usize| {
        let mut d = 0;
        for (k, c) in chars.iter().enumerate().skip(open) {
            match c {
                '{' => d += 1,
                '}' => {
                    d -= 1;
                    if d == 0 {
                        return k + 1;
                    }
                }
                _ => {}
            }
        }
        chars.len()
    };
    let mut i = 0;
    let mut stmt_start: Option<usize> = None;
    while i < chars.len() {
        let c = chars[i];
        if c == '#' && stmt_start.is_none() {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if !c.is_whitespace() && stmt_start.is_none() {
            stmt_start = Some(i);
        }
        match c {
            '{' | ';' => {
                let start = stmt_start.unwrap_or(i);
                let head: String = chars[start..i].iter().collect();
                let first = head.split_whitespace().next().unwrap_or("");
                if c == '{' && first == "namespace" {
                    // The namespace's own lines go; what's inside stays, and its `}` goes too.
                    let end = close_of(i);
                    blank(&mut out, start, i + 1);
                    blank(&mut out, end - 1, end);
                } else if first == "template" || (first == "class" && !head.contains('(')) {
                    // The whole declaration, through its body and `;`.
                    let mut end = if c == '{' { close_of(i) } else { i + 1 };
                    while end < chars.len() && chars[end] != ';' && chars[end].is_whitespace() {
                        end += 1;
                    }
                    if chars.get(end) == Some(&';') {
                        end += 1;
                    }
                    blank(&mut out, start, end);
                    i = end;
                    stmt_start = None;
                    continue;
                } else if c == '{' && head.contains("extern \"C\"") {
                    // `extern "C" {`: its functions are C's to read.
                }
                stmt_start = None;
            }
            '}' => stmt_start = None,
            _ => {}
        }
        i += 1;
    }
    out.into_iter().collect()
}

/// The public classes declared in a C++ header.
pub fn classes(header: &str) -> Vec<CppClass> {
    let (code, _) = strip_comments(header);
    let original: Vec<&str> = header.lines().collect();
    let chars: Vec<char> = code.chars().collect();
    let line_at = |pos: usize| chars[..pos].iter().filter(|&&c| c == '\n').count() + 1;
    // Scopes: (kind, name, depth when opened). kind: 'n' namespace, 'c' class, 'o' other.
    let mut scopes: Vec<(char, String)> = Vec::new();
    let mut out: Vec<CppClass> = Vec::new();
    let mut public = false;
    let mut stmt = String::new();
    let mut stmt_start = 0;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if stmt.trim().is_empty() {
            stmt_start = i;
        }
        let in_class = scopes.last().is_some_and(|s| s.0 == 'c');
        match c {
            '{' => {
                let head = stmt.trim().to_string();
                let words: Vec<&str> = head.split_whitespace().collect();
                if words.first() == Some(&"namespace") {
                    scopes.push(('n', words.get(1).copied().unwrap_or("").to_string()));
                } else if (words.first() == Some(&"class") || words.first() == Some(&"struct"))
                    && !head.contains('(')
                    && !head.starts_with("template")
                {
                    let name: String = words
                        .get(1)
                        .map(|w| {
                            w.chars()
                                .take_while(|c| c.is_alphanumeric() || *c == '_')
                                .collect()
                        })
                        .unwrap_or_default();
                    let ns: Vec<&str> = scopes
                        .iter()
                        .filter(|s| s.0 != 'o')
                        .map(|s| s.1.as_str())
                        .collect();
                    let qualified = if ns.is_empty() {
                        name.clone()
                    } else {
                        format!("{}::{name}", ns.join("::"))
                    };
                    let line = line_at(stmt_start);
                    let nested = scopes.iter().any(|s| s.0 == 'c');
                    if words[0] == "class" && !name.is_empty() && !nested {
                        out.push(CppClass {
                            name: name.clone(),
                            qualified,
                            line,
                            doc: doc_above(&original, line),
                            constructor: None,
                            methods: Vec::new(),
                            skipped: Vec::new(),
                        });
                        scopes.push(('c', name));
                        public = false;
                    } else {
                        scopes.push(('o', name));
                    }
                } else if in_class && head.contains('(') {
                    // An inline body: the declaration is everything before it; skip the body.
                    member(&mut out, &head, line_at(stmt_start), public, &original);
                    let mut d = 1;
                    i += 1;
                    while i < chars.len() && d > 0 {
                        match chars[i] {
                            '{' => d += 1,
                            '}' => d -= 1,
                            _ => {}
                        }
                        i += 1;
                    }
                    stmt.clear();
                    continue;
                } else {
                    scopes.push(('o', String::new()));
                }
                stmt.clear();
            }
            '}' => {
                if let Some(s) = scopes.pop()
                    && s.0 == 'c'
                {
                    public = false;
                }
                stmt.clear();
            }
            ';' => {
                if in_class {
                    let head = stmt.trim().to_string();
                    member(&mut out, &head, line_at(stmt_start), public, &original);
                }
                stmt.clear();
            }
            ':' if in_class && chars.get(i + 1) != Some(&':') && (i == 0 || chars[i - 1] != ':') => {
                let t = stmt.trim();
                if t == "public" || t == "private" || t == "protected" {
                    public = t == "public";
                    stmt.clear();
                } else {
                    stmt.push(c);
                }
            }
            '#' if stmt.trim().is_empty() => {
                // A preprocessor line: skip it.
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            _ => stmt.push(c),
        }
        i += 1;
    }
    out
}

/// One declaration inside the class being read.
fn member(out: &mut [CppClass], decl: &str, line: usize, public: bool, original: &[&str]) {
    let Some(class) = out.last_mut() else { return };
    if !public || !decl.contains('(') {
        return; // private, or a data member
    }
    let decl = decl.split_whitespace().collect::<Vec<_>>().join(" ");
    let open = decl.find('(').expect("checked");
    let close = decl.rfind(')').unwrap_or(decl.len());
    let before = decl[..open].trim();
    let params_text = &decl[open + 1..close.max(open + 1)];
    let after = decl.get(close + 1..).unwrap_or("").trim();
    let last = before.rsplit(' ').next().unwrap_or(before);
    let name = last.trim_start_matches(['*', '&']).to_string();
    if name.starts_with('~') {
        return; // the destructor is the free function
    }
    // `bool operator==(const T &o) const`: Python's `==`, for two objects of this class.
    let operator = before
        .find("operator")
        .map(|i| before[i + "operator".len()..].trim().to_string());
    let name = match operator.as_deref() {
        None => name,
        Some(op) => {
            let dunder = match op {
                "==" => "__eq__",
                "!=" => "__ne__",
                "<" => "__lt__",
                "<=" => "__le__",
                ">" => "__gt__",
                ">=" => "__ge__",
                "+" => "__add__",
                "-" => "__sub__",
                "*" => "__mul__",
                "/" => "__truediv__",
                _ => "",
            };
            let one_param = split_top(params_text)
                .iter()
                .filter(|p| !p.trim().is_empty())
                .count()
                == 1;
            if dunder.is_empty() || !one_param {
                class.skipped.push((
                    format!("operator{op}"),
                    line,
                    "an operator Python can't map yet (==, !=, <, <=, >, >=, +, -, *, / with one operand do)"
                        .into(),
                ));
                return;
            }
            dunder.to_string()
        }
    };
    let skip = |class: &mut CppClass, why: &str| class.skipped.push((name.clone(), line, why.to_string()));
    if after.contains("= delete") || after.contains("=delete") {
        return;
    }
    let words: Vec<&str> = before.split_whitespace().collect();
    if words
        .iter()
        .any(|w| ["template", "friend", "using", "typedef"].contains(w))
    {
        if words.contains(&"template") {
            skip(class, "a template; only concrete signatures cross");
        }
        return;
    }
    let is_static = words.contains(&"static");
    if after.contains("= 0") || after.contains("=0") {
        skip(
            class,
            "a pure virtual function: the class is abstract, so Python can't make one",
        );
        return;
    }
    let supported = "numbers, bool, pointers to them, const char *, std::string, std::vector of numbers";
    // The class itself, as a `const T&` operand or a `T` result.
    let class_name = class.name.clone();
    let parse = |t: &str| {
        let bare = t.replace("const ", "").replace(['&', ' '], "");
        if bare == class_name && !t.contains('*') && (!t.contains('&') || t.trim_start().starts_with("const"))
        {
            return Some(CppType::Object);
        }
        CppType::parse(t)
    };
    let mut params = Vec::new();
    for (k, p) in split_top(params_text).into_iter().enumerate() {
        let p = p.trim();
        if p.is_empty() || p == "void" {
            continue;
        }
        let (ty, pname) = split_cpp_param(p);
        match parse(&ty) {
            Some(CppType::Void) | None => {
                skip(class, &format!("parameter `{p}` doesn't cross ({supported} do)"));
                return;
            }
            Some(t) => params.push((
                t,
                if pname.is_empty() {
                    format!("arg{k}")
                } else {
                    pname
                },
            )),
        }
    }
    let doc = doc_above(original, line);
    if name == class.name {
        if class.constructor.is_none() {
            class.constructor = Some(CppMethod {
                name,
                ret: CppType::Void,
                params,
                is_const: false,
                is_static: false,
                line,
                doc,
            });
        }
        return;
    }
    // The result: what comes before the name, without specifiers, plus any `*`/`&` on the name.
    let ret_words: Vec<&str> = words[..words.len().saturating_sub(1)]
        .iter()
        .filter(|w| {
            ![
                "virtual",
                "inline",
                "explicit",
                "constexpr",
                "static",
                "[[nodiscard]]",
            ]
            .contains(w)
        })
        .copied()
        .collect();
    let marks: String = last.chars().take_while(|c| *c == '*' || *c == '&').collect();
    let ret_text = format!("{}{marks}", ret_words.join(" "));
    let ret_text = if operator.is_some() {
        ret_text.replace("operator", "")
    } else {
        ret_text
    };
    let Some(ret) = parse(&ret_text) else {
        skip(
            class,
            &format!(
                "returns `{}`, which doesn't cross ({supported} do)",
                ret_text.trim()
            ),
        );
        return;
    };
    class.methods.push(CppMethod {
        name,
        ret,
        params,
        is_const: after.starts_with("const"),
        is_static,
        line,
        doc,
    });
}

/// `const std::vector<double>& xs` → ("const std::vector<double>&", "xs"); `int` → ("int", "").
fn split_cpp_param(p: &str) -> (String, String) {
    let p = p.split('=').next().unwrap_or(p).trim();
    // The name is the last identifier, unless the whole thing is a type (`int`, `std::string&`).
    let at = p
        .rfind(|c: char| !(c.is_alphanumeric() || c == '_'))
        .map_or(0, |i| i + 1);
    let (ty, name) = (p[..at].trim(), &p[at..]);
    if ty.is_empty() || C_WORDS.contains(&name) || name == "string" || name.is_empty() {
        return (p.to_string(), String::new());
    }
    (ty.to_string(), name.to_string())
}

/// A parameter as the C scanner reads it.
fn c_params(t: &CppType, name: &str, class: &str) -> Vec<String> {
    match t {
        CppType::Void => Vec::new(),
        CppType::Object => vec![format!("const {class} *{name}")],
        CppType::C(c) => vec![format!("{c} {name}")],
        // With its length: the C scanner reads the pair as one `str`, and the next parameter
        // can't be mistaken for its length (`const char *item, int64_t count`).
        CppType::Str => vec![format!("const char *{name}"), format!("size_t {name}_len")],
        CppType::Vec(e) => vec![format!("const {e} *{name}"), format!("size_t {name}_len")],
    }
}

/// The C declaration of one generated function: its result, name and parameters.
fn c_decl(ret: &CppType, fname: &str, mut params: Vec<String>, class: &str) -> String {
    let (owned, ret_c) = match ret {
        CppType::Void => (false, "void".to_string()),
        CppType::Object => (true, format!("{class} *")),
        CppType::C(c) => (false, c.clone()),
        CppType::Str => (true, "char *".to_string()),
        CppType::Vec(e) => {
            params.push("size_t *out_len".to_string());
            (true, format!("{e} *"))
        }
    };
    let params = if params.is_empty() {
        "void".to_string()
    } else {
        params.join(", ")
    };
    let mark = if owned { "/* antweft: owned */\n" } else { "" };
    format!("{mark}{ret_c} {fname}({params});")
}

/// The C header that declares the classes' functions, for the C scanner.
pub fn c_header(source_header: &str, classes: &[CppClass]) -> String {
    let mut s = format!(
        "/* Generated by Antweft from {source_header}: C functions for its C++ classes. */\n\
         #include <stdbool.h>\n#include <stddef.h>\n#include <stdint.h>\n"
    );
    for k in classes.iter().filter(|k| k.constructor.is_some()) {
        let p = k.prefix();
        let _ = writeln!(s, "\n{}", k.doc.join("\n"));
        let _ = writeln!(s, "typedef struct {} {};", k.opaque(), k.name);
        let ctor = k.constructor.as_ref().expect("filtered");
        let ps: Vec<String> = ctor
            .params
            .iter()
            .flat_map(|(t, n)| c_params(t, n, &k.name))
            .collect();
        let _ = writeln!(s, "{}\n/* antweft: owned */", ctor.doc.join("\n"));
        let _ = writeln!(
            s,
            "{} *{p}_new({});",
            k.name,
            if ps.is_empty() {
                "void".into()
            } else {
                ps.join(", ")
            }
        );
        let _ = writeln!(s, "void {p}_free({} *self);", k.name);
        for m in &k.methods {
            let mut ps = Vec::new();
            if !m.is_static {
                let cst = if m.is_const { "const " } else { "" };
                ps.push(format!("{cst}{} *self", k.name));
            }
            ps.extend(m.params.iter().flat_map(|(t, n)| c_params(t, n, &k.name)));
            let _ = writeln!(s, "{}", m.doc.join("\n"));
            let _ = writeln!(s, "{}", c_decl(&m.ret, &format!("{p}_{}", m.name), ps, &k.name));
        }
    }
    s
}

/// The C++ argument for a parameter.
fn cpp_arg(t: &CppType, name: &str, qualified: &str) -> String {
    match t {
        CppType::Object => format!("*reinterpret_cast<const {qualified} *>({name})"),
        CppType::Str => format!("({name} ? std::string({name}, {name}_len) : std::string())"),
        CppType::Vec(e) => format!("std::vector<{e}>({name}, {name} + {name}_len)"),
        _ => name.to_string(),
    }
}

/// The C++ file defining those functions; it includes the user's header by `include`.
pub fn cpp_wrappers(include: &str, classes: &[CppClass]) -> String {
    let mut s = format!(
        "// Generated by Antweft: extern \"C\" functions for the C++ classes in {include}.\n\
         #include \"{include}\"\n#include <cstdio>\n#include <cstdlib>\n#include <cstring>\n#include <exception>\n\
         #include <string>\n#include <vector>\n\n\
         static void aw_cpp_failed(const char *where, const char *what) {{\n\
         \x20   std::fprintf(stderr, \"antweft: a C++ exception reached %s: %s\\n\", where, what);\n}}\n\n\
         // Results Python takes: copied into malloc'd memory, which Antweft frees.\n\
         static char *aw_cpp_str(const std::string &v) {{\n\
         \x20   char *p = static_cast<char *>(std::malloc(v.size() + 1));\n\
         \x20   if (p) std::memcpy(p, v.c_str(), v.size() + 1);\n    return p;\n}}\n\
         template <class T> static T *aw_cpp_vec(const std::vector<T> &v, size_t *out_len) {{\n\
         \x20   T *p = static_cast<T *>(std::malloc(sizeof(T) * (v.empty() ? 1 : v.size())));\n\
         \x20   if (p && !v.empty()) std::memcpy(p, v.data(), sizeof(T) * v.size());\n\
         \x20   *out_len = p ? v.size() : 0;\n    return p;\n}}\n\n\
         extern \"C\" {{\n"
    );
    let catch = |shown: &str, fallback: &str| {
        format!(
            "    }} catch (const std::exception &e) {{\n        aw_cpp_failed(\"{shown}\", e.what());\n    }} catch (...) {{\n        aw_cpp_failed(\"{shown}\", \"(not a std::exception)\");\n    }}\n{fallback}"
        )
    };
    for k in classes.iter().filter(|k| k.constructor.is_some()) {
        let p = k.prefix();
        let o = k.opaque();
        let q = &k.qualified;
        let _ = writeln!(s, "struct {o};");
        let ctor = k.constructor.as_ref().expect("filtered");
        let decl: Vec<String> = ctor.params.iter().flat_map(|(t, n)| c_params(t, n, &o)).collect();
        let args: Vec<String> = ctor.params.iter().map(|(t, n)| cpp_arg(t, n, q)).collect();
        let shown = format!("{}()", k.name);
        let _ = writeln!(
            s,
            "{o} *{p}_new({}) {{\n    try {{\n        return reinterpret_cast<{o} *>(new {q}({}));\n{}}}",
            if decl.is_empty() {
                "void".into()
            } else {
                decl.join(", ")
            },
            args.join(", "),
            catch(&shown, "    return nullptr;\n")
        );
        let _ = writeln!(
            s,
            "void {p}_free({o} *self) {{\n    delete reinterpret_cast<{q} *>(self);\n}}"
        );
        for m in &k.methods {
            let mut decl = Vec::new();
            if !m.is_static {
                let cst = if m.is_const { "const " } else { "" };
                decl.push(format!("{cst}{o} *self"));
            }
            decl.extend(
                m.params
                    .iter()
                    .flat_map(|(t, n)| c_params(t, n, &format!("struct {o}"))),
            );
            let args: Vec<String> = m.params.iter().map(|(t, n)| cpp_arg(t, n, q)).collect();
            // An operator is called as one: `*self == other`.
            let op = match m.name.as_str() {
                "__eq__" => Some("=="),
                "__ne__" => Some("!="),
                "__lt__" => Some("<"),
                "__le__" => Some("<="),
                "__gt__" => Some(">"),
                "__ge__" => Some(">="),
                "__add__" => Some("+"),
                "__sub__" => Some("-"),
                "__mul__" => Some("*"),
                "__truediv__" => Some("/"),
                _ => None,
            };
            let call = if let Some(op) = op {
                let cst = if m.is_const { "const " } else { "" };
                format!("(*reinterpret_cast<{cst}{q} *>(self) {op} {})", args.join(", "))
            } else if m.is_static {
                format!("{q}::{}({})", m.name, args.join(", "))
            } else {
                let cst = if m.is_const { "const " } else { "" };
                format!(
                    "reinterpret_cast<{cst}{q} *>(self)->{}({})",
                    m.name,
                    args.join(", ")
                )
            };
            let shown = format!("{}.{}()", k.name, m.name);
            let (ret_c, body, fallback) = match &m.ret {
                CppType::Void => ("void".to_string(), format!("{call};"), String::new()),
                CppType::Object => (
                    format!("{o} *"),
                    format!("return reinterpret_cast<{o} *>(new {q}({call}));"),
                    "    return nullptr;\n".to_string(),
                ),
                CppType::C(c) => (
                    c.clone(),
                    format!("return {call};"),
                    "    return {};\n".to_string(),
                ),
                CppType::Str => (
                    "char *".to_string(),
                    format!("return aw_cpp_str({call});"),
                    "    return nullptr;\n".to_string(),
                ),
                CppType::Vec(e) => {
                    decl.push("size_t *out_len".to_string());
                    (
                        format!("{e} *"),
                        format!("return aw_cpp_vec<{e}>({call}, out_len);"),
                        "    *out_len = 0;\n    return nullptr;\n".to_string(),
                    )
                }
            };
            let _ = writeln!(
                s,
                "{ret_c} {p}_{}({}) {{\n    try {{\n        {body}\n{}}}",
                m.name,
                if decl.is_empty() {
                    "void".into()
                } else {
                    decl.join(", ")
                },
                catch(&shown, &fallback)
            );
        }
    }
    s.push_str("}\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const HPP: &str = "#include <cstdint>\n#include <vector>\n\nnamespace antweft_ai {\n\n\
        /// An index of vectors.\nclass VectorIndex {\npublic:\n    explicit VectorIndex(int32_t dim);\n\
        \x20   /// Adds one vector.\n    int32_t add_vector(const float* data, size_t len);\n    size_t size() const;\n\
        \x20   int32_t dimension() const { return dim_; }\n    void name(const std::string &s);\n\
        \x20   static VectorIndex *make();\n    ~VectorIndex();\n\nprivate:\n    int32_t secret() const;\n\
        \x20   int32_t dim_;\n    std::vector<std::vector<float>> vectors_;\n};\n\n}\n\nextern \"C\" {\nint f(void);\n}\n";

    #[test]
    fn reads_public_classes() {
        let k = classes(HPP);
        assert_eq!(k.len(), 1, "{k:#?}");
        let k = &k[0];
        assert_eq!(k.qualified, "antweft_ai::VectorIndex");
        assert_eq!(k.line, 7);
        assert_eq!(k.prefix(), "vector_index");
        let ctor = k.constructor.as_ref().unwrap();
        assert_eq!(
            ctor.params,
            vec![(CppType::C("int32_t".into()), "dim".to_string())]
        );
        let c = |t: &str| CppType::C(t.into());
        let names: Vec<(&str, CppType, bool)> = k
            .methods
            .iter()
            .map(|m| (m.name.as_str(), m.ret.clone(), m.is_const))
            .collect();
        assert_eq!(
            names,
            vec![
                ("add_vector", c("int32_t"), false),
                ("size", c("size_t"), true),
                ("dimension", c("int32_t"), true),
                ("name", CppType::Void, false),
                ("make", c("VectorIndex*"), false),
            ]
            .into_iter()
            .filter(|(n, _, _)| *n != "make")
            .collect::<Vec<_>>()
        );
        assert_eq!(k.methods[0].params[0], (c("const float*"), "data".to_string()));
        assert_eq!(k.methods[0].doc, vec!["/// Adds one vector.".to_string()]);
        assert_eq!(k.methods[3].params[0], (CppType::Str, "s".to_string()));
        // `static VectorIndex *make()` returns a pointer to a class, which isn't a C type.
        let skipped: Vec<&str> = k.skipped.iter().map(|s| s.0.as_str()).collect();
        assert_eq!(skipped, vec!["make"]);
    }

    #[test]
    fn strings_vectors_references_and_statics_cross() {
        let k = classes(
            "#include <string>\n#include <vector>\nclass Doc {\npublic:\n    Doc(const std::string &title, std::vector<double> xs);\n\
                 std::string title() const;\n    const std::string &label() const;\n    std::vector<int64_t> lengths(std::string_view s) const;\n\
                 double scale(const double &by);\n    static int64_t made();\n    void set(int64_t &out);\n\
                 std::vector<std::string> words() const;\n    bool operator==(const Doc &o) const;\n    template <class T> T get();\n};\n",
        );
        let k = &k[0];
        let ctor = k.constructor.as_ref().unwrap();
        assert_eq!(
            ctor.params,
            vec![
                (CppType::Str, "title".to_string()),
                (CppType::Vec("double".into()), "xs".to_string())
            ]
        );
        let m = |n: &str| k.methods.iter().find(|m| m.name == n).unwrap();
        assert_eq!(m("title").ret, CppType::Str);
        assert_eq!(m("label").ret, CppType::Str);
        assert_eq!(m("lengths").ret, CppType::Vec("int64_t".into()));
        assert_eq!(m("lengths").params[0].0, CppType::Str);
        assert_eq!(m("scale").params[0].0, CppType::C("double".into()));
        assert!(m("made").is_static);
        let skipped: Vec<&str> = k.skipped.iter().map(|s| s.0.as_str()).collect();
        assert_eq!(skipped, vec!["set", "words", "get"]);
        assert_eq!(m("__eq__").params[0].0, CppType::Object);
        let h = c_header("doc.hpp", std::slice::from_ref(k));
        assert!(
            h.contains("Doc *doc_new(const char *title, size_t title_len, const double *xs, size_t xs_len);"),
            "{h}"
        );
        assert!(
            h.contains("/* antweft: owned */\nchar * doc_title(const Doc *self);"),
            "{h}"
        );
        assert!(
            h.contains(
                "int64_t * doc_lengths(const Doc *self, const char *s, size_t s_len, size_t *out_len);"
            ),
            "{h}"
        );
        assert!(h.contains("int64_t doc_made(void);"), "{h}");
        let c = cpp_wrappers("doc.hpp", std::slice::from_ref(k));
        assert!(
            c.contains("new Doc((title ? std::string(title, title_len) : std::string()), std::vector<double>(xs, xs + xs_len))"),
            "{c}"
        );
        assert!(c.contains("return Doc::made();"), "{c}");
        assert!(c.contains("return aw_cpp_vec<int64_t>("), "{c}");
        assert!(
            c.contains("(*reinterpret_cast<const Doc *>(self) == *reinterpret_cast<const Doc *>(o))"),
            "{c}"
        );
    }

    #[test]
    fn the_c_view_keeps_only_c() {
        let v = c_view(
            "#include <string>\nnamespace n {\nclass A {\npublic:\n  A(int x);\n};\n}\ntemplate <class T> T id(T x) { return x; }\nint f(void);\n",
        );
        assert_eq!(v.lines().count(), 9);
        assert!(v.contains("#include <string>"), "{v}");
        assert!(v.contains("int f(void);"), "{v}");
        assert!(
            !v.contains("class") && !v.contains("namespace") && !v.contains("template"),
            "{v}"
        );
        assert_eq!(v.lines().nth(8), Some("int f(void);"));
    }

    #[test]
    fn generates_c_functions_and_wrappers() {
        let k = classes(HPP);
        let h = c_header("vector_core.hpp", &k);
        assert!(
            h.contains("typedef struct aw_cls_VectorIndex VectorIndex;"),
            "{h}"
        );
        assert!(h.contains("VectorIndex *vector_index_new(int32_t dim);"), "{h}");
        assert!(
            h.contains("int32_t vector_index_add_vector(VectorIndex *self, const float* data, size_t len);"),
            "{h}"
        );
        assert!(
            h.contains("size_t vector_index_size(const VectorIndex *self);"),
            "{h}"
        );
        let c = cpp_wrappers("/p/vector_core.hpp", &k);
        assert!(c.contains("new antweft_ai::VectorIndex(dim)"), "{c}");
        assert!(
            c.contains("reinterpret_cast<const antweft_ai::VectorIndex *>(self)->size()"),
            "{c}"
        );
        assert!(
            c.contains("delete reinterpret_cast<antweft_ai::VectorIndex *>(self);"),
            "{c}"
        );
    }
}
