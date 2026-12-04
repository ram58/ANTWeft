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
    /// What C++ calls when it isn't `name`: a template instance (`get<int64_t>`), or a free
    /// function's qualified name (`geo::mean`).
    pub call: Option<String>,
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
    /// `std::vector<std::string>`, `std::map<K, V>` or `std::unordered_map<K, V>` (keys `std::string`
    /// or numbers; values those or `bool`): a `list[str]` or `dict` in Python, crossing as a
    /// length-prefixed byte payload both sides of the generated code read and write.
    /// `kind`: `ls`, or `m` plus a letter each for key and value (`s` string, `i` integer,
    /// `f` float, `b` bool); `cpp`: the C++ type.
    Codec { kind: String, cpp: String },
    /// The class itself: a `const T&` parameter (an object Python passes) or a `T` result (a new
    /// object, copied).
    Object,
    /// A non-const `T&` of a number or `bool`: an output Python doesn't pass; it comes back
    /// after the result. Crosses as a trailing `T *out_<name>`.
    Out(String),
    /// A non-const `std::string&`, `std::vector<number>&`, list of strings or map: the result of a
    /// `void` function with no other output (checked in [`member`]).
    OutRet(Box<CppType>),
    /// Another class of the header (or this one, non-const): `const Other&`, `Other&`, `Other*` or
    /// `Other` as a parameter, `Other` as a result (a new object). `by`: `&`, `*` or `v` (value);
    /// `qualified` is filled in once the whole header is read.
    Class {
        name: String,
        qualified: String,
        mutable: bool,
        by: char,
    },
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
            // A non-const `std::string&` is an output.
            if by_ref && !is_const {
                return (plain == "string").then(|| CppType::OutRet(Box::new(CppType::Str)));
            }
            return Some(CppType::Str);
        }
        if by_ref && !is_const {
            // An output: numbers and `bool` come back after the result; a vector, list of
            // strings or map is the result of a `void` function.
            if c_type_ok(&base) && !base.contains('*') && base != "void" && base != "char" {
                return Some(CppType::Out(base));
            }
            let inner = CppType::parse(&format!("const {base}&"))?;
            return matches!(inner, CppType::Vec(_) | CppType::Codec { .. })
                .then(|| CppType::OutRet(Box::new(inner)));
        }
        // Lists of strings and maps: the byte payload (see `Codec`).
        let letter = |t: &str| -> Option<char> {
            let t = t.trim();
            let p = t.trim_start_matches("std::");
            if p == "string" {
                Some('s')
            } else if t == "bool" {
                Some('b')
            } else if t == "float" || t == "double" {
                Some('f')
            } else if c_type_ok(t) && !t.contains('*') && t != "void" && t != "char" {
                Some('i')
            } else {
                None
            }
        };
        if !by_ref || is_const {
            if let Some(inner) = plain.strip_prefix("vector<").and_then(|r| r.strip_suffix('>'))
                && letter(inner) == Some('s')
            {
                return Some(CppType::Codec {
                    kind: "ls".into(),
                    cpp: "std::vector<std::string>".into(),
                });
            }
            for map in ["map<", "unordered_map<"] {
                if let Some(inner) = plain.strip_prefix(map).and_then(|r| r.strip_suffix('>')) {
                    let kv = split_top(inner);
                    if kv.len() != 2 {
                        return None;
                    }
                    let (k, v) = (letter(kv[0])?, letter(kv[1])?);
                    if k == 'b' {
                        return None;
                    }
                    let fix = |t: &str| {
                        let t = t.trim();
                        if t.starts_with("string") {
                            format!("std::{t}")
                        } else {
                            t.to_string()
                        }
                    };
                    return Some(CppType::Codec {
                        kind: format!("m{k}{v}"),
                        cpp: format!("std::{map}{}, {}>", fix(kv[0]), fix(kv[1])),
                    });
                }
            }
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
    /// Public base classes (`class Circle : public Shape`): their methods are this class's too.
    pub bases: Vec<String>,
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

    /// The header's free functions, not a class.
    pub fn is_free(&self) -> bool {
        self.name.is_empty()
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
    c_view_of(header, true)
}

/// [`c_view`]; with `free` false, the header's functions outside `extern "C"` stay as C reads
/// them (a C header: see [`free_functions_cross`]).
pub fn c_view_of(header: &str, free: bool) -> String {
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
    // Open blocks: 'n' namespace, 'C' `extern "C"`, 'o' anything else (a struct, an enum).
    // Functions declared where every open block is a namespace are C++ functions, not C's.
    let mut open: Vec<char> = Vec::new();
    let cpp_function = |head: &str, open: &[char]| {
        let first = head.split_whitespace().next().unwrap_or("");
        free && open.iter().all(|b| *b == 'n')
            && head.contains('(')
            && !head.contains("extern \"C\"")
            && !["typedef", "using", "static_assert", "struct", "enum", "union"].contains(&first)
    };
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
                    open.push('n');
                } else if first == "template"
                    || (first == "class" && !head.contains('('))
                    || cpp_function(&head, &open)
                {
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
                    open.push('C');
                } else if c == '{' {
                    open.push('o');
                }
                stmt_start = None;
            }
            '}' => {
                open.pop();
                stmt_start = None;
            }
            _ => {}
        }
        i += 1;
    }
    out.into_iter().collect()
}

/// The public classes declared in a C++ header, and its free functions (see [`CppClass::is_free`]).
pub fn classes(header: &str) -> Vec<CppClass> {
    classes_of(header, true)
}

/// [`classes`]; with `free` false, without the free functions (a C header).
pub fn classes_of(header: &str, free: bool) -> Vec<CppClass> {
    let original: Vec<&str> = header.lines().collect();
    let mut out = classes_in(header, &original);
    if !free {
        out.retain(|k| !k.is_free());
    }
    resolve_classes(&mut out);
    inherit(&mut out);
    out
}

/// A derived class gets its public bases' methods and static functions (those it doesn't
/// override, and not operators taking the base's own type). Bases come first in a header.
fn inherit(out: &mut [CppClass]) {
    for i in 0..out.len() {
        for base in out[i].bases.clone() {
            let Some(b) = out[..i].iter().find(|k| k.name == base) else {
                continue;
            };
            let inherited: Vec<CppMethod> = b
                .methods
                .iter()
                .filter(|m| !m.params.iter().any(|(t, _)| *t == CppType::Object) && m.ret != CppType::Object)
                .filter(|m| !out[i].methods.iter().any(|own| own.name == m.name))
                .cloned()
                .collect();
            out[i].methods.extend(inherited);
        }
    }
}

/// Class templates with `antweft: instantiate Name<T1> as Alias, ...` above them: each
/// instance read as its own class, from the body with the types put in.
fn instantiate_template(
    head: &str,
    body: &str,
    brace_line: usize,
    original: &[&str],
    ns: &str,
    line: usize,
) -> Vec<CppClass> {
    let words: Vec<&str> = head.split_whitespace().collect();
    let name: String = words
        .iter()
        .skip_while(|w| **w != "class" && **w != "struct")
        .nth(1)
        .map(|w| {
            w.chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect()
        })
        .unwrap_or_default();
    let params: Vec<String> = head
        .find('<')
        .and_then(|a| head.rfind('>').map(|b| &head[a + 1..b]))
        .map(|inner| {
            inner
                .split(',')
                .filter_map(|p| {
                    p.split_whitespace()
                        .last()
                        .map(|w| w.trim_start_matches(['&', '*']).to_string())
                })
                .collect()
        })
        .unwrap_or_default();
    // The annotation, in the comment lines just above the template.
    let mut l = line.saturating_sub(1);
    let mut list = None;
    while l > 0 && original[l - 1].trim_start().starts_with("//") {
        if let Some(i) = original[l - 1].find("antweft: instantiate") {
            list = Some(
                original[l - 1][i + "antweft: instantiate".len()..]
                    .trim()
                    .to_string(),
            );
        }
        l -= 1;
    }
    let Some(list) = list else {
        return vec![CppClass {
            name: name.clone(),
            qualified: format!("{ns}{name}"),
            line,
            doc: Vec::new(),
            constructor: None,
            methods: Vec::new(),
            skipped: vec![(
                name.clone(),
                line,
                format!(
                    "a class template; add `// antweft: instantiate {name}<int64_t> as {name}I64` above it"
                ),
            )],
            bases: Vec::new(),
        }];
    };
    let mut out = Vec::new();
    for entry in split_top(&list) {
        let entry = entry.trim();
        let (inst, alias) = match entry.split_once(" as ") {
            Some((a, b)) => (a.trim(), b.trim().to_string()),
            None => (entry, String::new()),
        };
        let Some(args) = inst
            .find('<')
            .and_then(|a| inst.rfind('>').map(|b| &inst[a + 1..b]))
        else {
            continue;
        };
        let args: Vec<&str> = split_top(args).into_iter().map(str::trim).collect();
        if args.len() != params.len() || alias.is_empty() {
            continue;
        }
        // Whole-word replacement of each type parameter, and of the class name (constructor,
        // `const Stack &` operands) by the alias.
        let replace_word = |text: &str, from: &str, to: &str| {
            let mut s = String::new();
            let mut rest = text;
            while let Some(i) = rest.find(from) {
                let before = rest[..i].chars().next_back();
                let after = rest[i + from.len()..].chars().next();
                let ident = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
                s.push_str(&rest[..i]);
                s.push_str(if ident(before) || ident(after) { from } else { to });
                rest = &rest[i + from.len()..];
            }
            s.push_str(rest);
            s
        };
        let mut b = body.to_string();
        for (p, a) in params.iter().zip(&args) {
            b = replace_word(&b, p, a);
        }
        let b = replace_word(&b, &name, &alias);
        let synth = format!(
            "{}class {alias} {{{b}}};\n",
            "\n".repeat(brace_line.saturating_sub(1))
        );
        for mut k in classes_in(&synth, original) {
            k.qualified = format!("{ns}{name}<{}>", args.join(", "));
            k.line = line;
            k.doc = doc_above(original, line)
                .into_iter()
                .filter(|d| !d.contains("antweft:"))
                .collect();
            out.push(k);
        }
    }
    out
}

fn classes_in(header: &str, original: &[&str]) -> Vec<CppClass> {
    let (code, _) = strip_comments(header);
    let chars: Vec<char> = code.chars().collect();
    let line_at = |pos: usize| chars[..pos].iter().filter(|&&c| c == '\n').count() + 1;
    // Scopes: (kind, name, depth when opened). kind: 'n' namespace, 'c' class, 'o' other.
    let mut scopes: Vec<(char, String)> = Vec::new();
    let mut out: Vec<CppClass> = Vec::new();
    // The header's free functions (outside `extern "C"`), kept as a class with no name.
    let mut free = CppClass {
        name: String::new(),
        qualified: String::new(),
        line: 0,
        doc: Vec::new(),
        constructor: None,
        methods: Vec::new(),
        skipped: Vec::new(),
        bases: Vec::new(),
    };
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
                } else if head.starts_with("template")
                    && (head.contains("class ") || head.contains("struct "))
                    && !head.contains('(')
                    && !scopes.iter().any(|s| s.0 == 'c')
                {
                    // A class template: read per instance, then skip its body here.
                    let mut d = 1;
                    let mut end = i + 1;
                    while end < chars.len() && d > 0 {
                        match chars[end] {
                            '{' => d += 1,
                            '}' => d -= 1,
                            _ => {}
                        }
                        end += 1;
                    }
                    let body: String = chars[i + 1..end.saturating_sub(1)].iter().collect();
                    let ns: String = scopes
                        .iter()
                        .filter(|s| s.0 == 'n')
                        .map(|s| format!("{}::", s.1))
                        .collect();
                    let is_class = head.contains("class ");
                    if is_class {
                        out.extend(instantiate_template(
                            &head,
                            &body,
                            line_at(i),
                            original,
                            &ns,
                            line_at(stmt_start),
                        ));
                    }
                    i = end;
                    stmt.clear();
                    continue;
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
                        // `class Circle final : public Shape, private Detail`: the public bases.
                        let bases: Vec<String> = head
                            .match_indices(':')
                            .find(|(at, _)| {
                                head.as_bytes().get(at + 1) != Some(&b':')
                                    && (*at == 0 || head.as_bytes()[at - 1] != b':')
                            })
                            .map(|(at, _)| {
                                split_top(&head[at + 1..])
                                    .into_iter()
                                    .filter_map(|b| {
                                        let w: Vec<&str> = b.split_whitespace().collect();
                                        (w.first() == Some(&"public"))
                                            .then(|| {
                                                w.last()
                                                    .map(|n| n.rsplit("::").next().unwrap_or(n).to_string())
                                            })
                                            .flatten()
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        out.push(CppClass {
                            name: name.clone(),
                            qualified,
                            line,
                            doc: doc_above(original, line),
                            constructor: None,
                            methods: Vec::new(),
                            skipped: Vec::new(),
                            bases,
                        });
                        scopes.push(('c', name));
                        public = false;
                    } else {
                        scopes.push(('o', name));
                    }
                } else if (in_class || scopes.iter().all(|s| s.0 == 'n') && !head.contains("extern \"C\""))
                    && head.contains('(')
                {
                    // An inline body: the declaration is everything before it; skip the body.
                    if in_class {
                        if let Some(k) = out.last_mut() {
                            member(k, &head, line_at(stmt_start), public, original);
                        }
                    } else {
                        free_function(&mut free, &scopes, &head, line_at(stmt_start), original);
                    }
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
                let head = stmt.trim().to_string();
                if in_class {
                    if let Some(k) = out.last_mut() {
                        member(k, &head, line_at(stmt_start), public, original);
                    }
                } else if scopes.iter().all(|s| s.0 == 'n') && head.contains('(') {
                    free_function(&mut free, &scopes, &head, line_at(stmt_start), original);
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
    if !free.methods.is_empty() || !free.skipped.is_empty() {
        out.push(free);
    }
    out
}

/// A free function declared outside `extern "C"`: a C++ function Python calls through a generated
/// `aw_cpp_fn_<name>`. Not `static` ones (they're the header's own), operators, or macro calls.
fn free_function(free: &mut CppClass, scopes: &[(char, String)], head: &str, line: usize, original: &[&str]) {
    let decl = head.split_whitespace().collect::<Vec<_>>().join(" ");
    let Some(open) = decl.find('(') else { return };
    let before = &decl[..open];
    let words: Vec<&str> = before.split_whitespace().collect();
    if words.len() < 2
        || decl.contains("extern \"C\"")
        || before.contains("operator")
        || words.iter().any(|w| {
            [
                "static",
                "typedef",
                "using",
                "static_assert",
                "friend",
                "extern",
                "#define",
            ]
            .contains(w)
        })
    {
        return;
    }
    let ns: String = scopes
        .iter()
        .filter(|s| s.0 == 'n' && !s.1.is_empty())
        .map(|s| format!("{}::", s.1))
        .collect();
    let first = free.methods.len();
    member(free, &decl, line, true, original);
    for m in &mut free.methods[first..] {
        m.is_static = true;
        m.call = Some(format!(
            "{ns}{}",
            m.call.clone().unwrap_or_else(|| m.name.clone())
        ));
    }
}

/// Are `header`'s functions outside `extern "C"` C++ functions (crossing through wrappers)? Yes
/// when the code is C++ (some source in `sources`, relative to `root`, is), unless a C source
/// includes the header: then it's a C header, its functions defined in C.
pub fn free_functions_cross(
    root: &std::path::Path,
    sources: &[std::path::PathBuf],
    header: &std::path::Path,
) -> bool {
    let ext = |s: &std::path::PathBuf| s.extension().and_then(|e| e.to_str()).unwrap_or("").to_string();
    if !sources
        .iter()
        .any(|s| matches!(ext(s).as_str(), "cpp" | "cc" | "cxx"))
    {
        return false;
    }
    let Some(name) = header.file_name().and_then(|n| n.to_str()) else {
        return true;
    };
    !sources.iter().filter(|s| ext(s) == "c").any(|s| {
        std::fs::read_to_string(root.join(s)).is_ok_and(|t| {
            t.lines()
                .any(|l| l.trim_start().starts_with("#") && l.contains("include") && l.contains(name))
        })
    })
}

/// Does the header need generated wrappers: a class Python can make, or a free function?
pub fn needs_wrappers(classes: &[CppClass]) -> bool {
    classes
        .iter()
        .any(|k| k.constructor.is_some() || k.is_free() && !k.methods.is_empty())
}

/// Other classes as parameters and results: each must be a class of this header Python can make;
/// members naming any other type are left out, with why.
fn resolve_classes(out: &mut [CppClass]) {
    let known: Vec<(String, String)> = out
        .iter()
        .filter(|k| k.constructor.is_some())
        .map(|k| (k.name.clone(), k.qualified.clone()))
        .collect();
    let fix = |t: &mut CppType| -> Result<(), String> {
        if let CppType::Class { name, qualified, .. } = t {
            match known.iter().find(|(n, _)| n == name) {
                Some((_, q)) => *qualified = q.clone(),
                None => {
                    return Err(format!(
                        "uses `{name}`, which isn't a class of this header Python can make (crossing: numbers, bool, \
                         strings, std::vector of numbers, lists of strings, maps, and the header's classes)"
                    ));
                }
            }
        }
        Ok(())
    };
    for k in out.iter_mut() {
        let mut why = Vec::new();
        if let Some(c) = &mut k.constructor
            && let Err(e) = c.params.iter_mut().try_for_each(|(t, _)| fix(t))
        {
            why.push((k.name.clone(), c.line, e));
            k.constructor = None;
        }
        k.methods.retain_mut(|m| {
            let r = m
                .params
                .iter_mut()
                .map(|(t, _)| t)
                .chain(std::iter::once(&mut m.ret))
                .try_for_each(&fix);
            match r {
                Ok(()) => true,
                Err(e) => {
                    why.push((m.name.clone(), m.line, e));
                    false
                }
            }
        });
        k.skipped.extend(why);
    }
}

/// The `antweft: instantiate ...` list in the comment lines just above `line` (1-based).
fn instantiate_list(original: &[&str], line: usize) -> Option<String> {
    let mut l = line.saturating_sub(1);
    while l > 0 && l <= original.len() {
        let t = original[l - 1].trim_start();
        if !(t.starts_with("//") || t.starts_with("/*") || t.starts_with('*')) {
            break;
        }
        if let Some(i) = original[l - 1].find("antweft: instantiate") {
            return Some(
                original[l - 1][i + "antweft: instantiate".len()..]
                    .trim()
                    .trim_end_matches("*/")
                    .trim()
                    .to_string(),
            );
        }
        l -= 1;
    }
    None
}

/// `text` with every whole-word `from` replaced by `to`.
fn replace_word(text: &str, from: &str, to: &str) -> String {
    let mut s = String::new();
    let mut rest = text;
    while let Some(i) = rest.find(from) {
        let before = rest[..i].chars().next_back();
        let after = rest[i + from.len()..].chars().next();
        let ident = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        s.push_str(&rest[..i]);
        s.push_str(if ident(before) || ident(after) { from } else { to });
        rest = &rest[i + from.len()..];
    }
    s.push_str(rest);
    s
}

/// A function template's instances, each read as its own function: `antweft: instantiate
/// get<int64_t> as get_int, get<double> as get_float` above it.
fn member_template(class: &mut CppClass, decl: &str, line: usize, public: bool, original: &[&str]) {
    let Some(rest) = decl.strip_prefix("template").map(str::trim_start) else {
        return;
    };
    // `<class T, typename U>`: the parameters' names, and the declaration after them.
    let mut d = 0;
    let Some(close) = rest.char_indices().find_map(|(k, c)| {
        match c {
            '<' => d += 1,
            '>' => d -= 1,
            _ => {}
        }
        (d == 0 && c == '>').then_some(k)
    }) else {
        return;
    };
    let params: Vec<String> = split_top(&rest[1..close])
        .into_iter()
        .filter_map(|p| p.split('=').next()?.split_whitespace().last().map(String::from))
        .collect();
    let body = rest[close + 1..].trim();
    let name = body
        .find('(')
        .and_then(|i| body[..i].split_whitespace().last())
        .unwrap_or("")
        .trim_start_matches(['*', '&'])
        .to_string();
    let Some(list) = instantiate_list(original, line) else {
        class.skipped.push((
            name.clone(),
            line,
            format!(
                "a function template; add `// antweft: instantiate {name}<int64_t> as {name}_i64` above it"
            ),
        ));
        return;
    };
    for entry in split_top(&list) {
        let Some((inst, alias)) = entry.trim().split_once(" as ") else {
            continue;
        };
        let (inst, alias) = (inst.trim(), alias.trim());
        let Some(args) = inst
            .find('<')
            .and_then(|a| inst.rfind('>').map(|b| &inst[a + 1..b]))
        else {
            continue;
        };
        if inst[..inst.find('<').unwrap_or(0)].trim() != name {
            continue;
        }
        let args: Vec<&str> = split_top(args).into_iter().map(str::trim).collect();
        if args.len() != params.len() {
            class.skipped.push((
                alias.to_string(),
                line,
                format!(
                    "`{inst}` names {} types; `{name}` takes {}",
                    args.len(),
                    params.len()
                ),
            ));
            continue;
        }
        let mut b = body.to_string();
        for (p, a) in params.iter().zip(&args) {
            b = replace_word(&b, p, a);
        }
        let before = class.methods.len();
        member(class, &b, line, public, original);
        if class.methods.len() > before
            && let Some(m) = class.methods.last_mut()
        {
            m.name = alias.to_string();
            m.call = Some(format!("{name}<{}>", args.join(", ")));
            m.doc.retain(|d| !d.contains("antweft:"));
        }
    }
}

/// One declaration inside the class being read (or, for `class.name` empty, a free function).
fn member(class: &mut CppClass, decl: &str, line: usize, public: bool, original: &[&str]) {
    if !public || !decl.contains('(') {
        return; // private, or a data member
    }
    let decl = decl.split_whitespace().collect::<Vec<_>>().join(" ");
    if decl.starts_with("template") {
        member_template(class, &decl, line, public, original);
        return;
    }
    let open = decl.find('(').expect("checked");
    // The `)` matching it: a constructor's initialiser list (`: side_(side)`) comes after.
    let close = {
        let mut d = 0;
        decl[open..]
            .char_indices()
            .find_map(|(k, c)| {
                match c {
                    '(' => d += 1,
                    ')' => d -= 1,
                    _ => {}
                }
                (d == 0).then_some(open + k)
            })
            .unwrap_or(decl.len())
    };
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
    let supported = "numbers, bool, pointers to them, const char *, std::string, std::vector of numbers, \
                     lists of strings, maps, the header's classes";
    // The class itself, as a `const T&` operand or a `T` result.
    let class_name = class.name.clone();
    let parse = |t: &str| {
        let bare = t.replace("const ", "").replace(['&', '*', ' '], "");
        if !class_name.is_empty()
            && bare == class_name
            && !t.contains('*')
            && (!t.contains('&') || t.trim_start().starts_with("const"))
        {
            return Some(CppType::Object);
        }
        CppType::parse(t).or_else(|| {
            // Another class (or this one by pointer or non-const reference): checked against the
            // header's classes once all are read.
            let name = bare.rsplit("::").next().unwrap_or(&bare).to_string();
            let ident = !name.is_empty()
                && name.chars().all(|c| c.is_alphanumeric() || c == '_')
                && !name.starts_with(|c: char| c.is_ascii_digit())
                && !C_WORDS.contains(&name.as_str());
            let stars = t.matches('*').count();
            (ident && stars <= 1 && !(stars == 1 && t.contains('&'))).then(|| CppType::Class {
                name,
                qualified: String::new(),
                mutable: !t.trim_start().starts_with("const"),
                by: if t.contains('*') {
                    '*'
                } else if t.contains('&') {
                    '&'
                } else {
                    'v'
                },
            })
        })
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
    let outputs = params
        .iter()
        .filter(|(t, _)| matches!(t, CppType::Out(_) | CppType::OutRet(_)))
        .count();
    if name == class.name {
        if outputs > 0 {
            skip(class, "a constructor with an output (a non-const reference)");
            return;
        }
        if class.constructor.is_none() {
            class.constructor = Some(CppMethod {
                name,
                ret: CppType::Void,
                params,
                is_const: false,
                is_static: false,
                line,
                doc,
                call: None,
            });
        }
        return;
    }
    if class.methods.iter().any(|m| m.name == name) {
        skip(
            class,
            "an overload of a function already crossing; Python has one function per name, so the first one crosses \
             (give this one its own name, or an `antweft: instantiate` alias for a template)",
        );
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
    let ret = match parse(&ret_text) {
        Some(CppType::Class {
            by: '*' | '&',
            name: cls,
            ..
        }) => {
            skip(
                class,
                &format!(
                    "returns a pointer or reference to `{cls}`, and who owns it isn't known; return `{cls}` by value"
                ),
            );
            return;
        }
        Some(CppType::Out(_) | CppType::OutRet(_)) | None => {
            skip(
                class,
                &format!(
                    "returns `{}`, which doesn't cross ({supported} do)",
                    ret_text.trim()
                ),
            );
            return;
        }
        Some(r) => r,
    };
    // A string, vector, list or map output is the result: only of a `void` function, alone.
    if params.iter().any(|(t, _)| matches!(t, CppType::OutRet(_))) && (outputs > 1 || ret != CppType::Void) {
        skip(
            class,
            "a non-const reference to a string, vector or map is an output only for a `void` function with no other \
             output (numbers and bool can be several)",
        );
        return;
    }
    class.methods.push(CppMethod {
        name,
        ret,
        params,
        is_const: after.starts_with("const"),
        is_static,
        line,
        doc,
        call: None,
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

/// The C name of another class: its typedef in the generated header, its struct in the wrappers.
fn class_c(name: &str, wrapper: bool) -> String {
    if wrapper {
        format!("struct aw_cls_{name}")
    } else {
        name.to_string()
    }
}

/// The C parameters of a function: inputs in order, then outputs (`T *out_x`), which the C
/// scanner reads as results when they're last.
fn c_param_list(params: &[(CppType, String)], class: &str, wrapper: bool) -> Vec<String> {
    let (outs, ins): (Vec<_>, Vec<_>) = params.iter().partition(|(t, _)| matches!(t, CppType::Out(_)));
    ins.into_iter()
        .chain(outs)
        .flat_map(|(t, n)| c_params(t, n, class, wrapper))
        .collect()
}

/// What a function returns in C: a single non-number output's value, or its own result.
fn c_result(m: &CppMethod) -> CppType {
    m.params
        .iter()
        .find_map(|(t, _)| match t {
            CppType::OutRet(inner) => Some((**inner).clone()),
            _ => None,
        })
        .unwrap_or_else(|| m.ret.clone())
}

/// A parameter as the C scanner reads it.
fn c_params(t: &CppType, name: &str, class: &str, wrapper: bool) -> Vec<String> {
    match t {
        CppType::Void | CppType::OutRet(_) => Vec::new(),
        CppType::Out(c) => vec![format!("{c} *out_{name}")],
        CppType::Class {
            name: cn, mutable, ..
        } => vec![format!(
            "{}{} *{name}",
            if *mutable { "" } else { "const " },
            class_c(cn, wrapper)
        )],
        CppType::Object => vec![format!("const {class} *{name}")],
        CppType::C(c) => vec![format!("{c} {name}")],
        // With its length: the C scanner reads the pair as one `str`, and the next parameter
        // can't be mistaken for its length (`const char *item, int64_t count`).
        CppType::Str => vec![format!("const char *{name}"), format!("size_t {name}_len")],
        CppType::Vec(e) => vec![format!("const {e} *{name}"), format!("size_t {name}_len")],
        CppType::Codec { kind, .. } => vec![
            format!("const aw_codec_{kind} *{name}"),
            format!("size_t {name}_len"),
        ],
    }
}

/// The C declaration of one generated function: its result, name and parameters.
fn c_decl(ret: &CppType, fname: &str, mut params: Vec<String>, class: &str) -> String {
    let (owned, ret_c) = match ret {
        CppType::Void | CppType::Out(_) | CppType::OutRet(_) => (false, "void".to_string()),
        CppType::Object => (true, format!("{class} *")),
        CppType::Class { name, .. } => (true, format!("{name} *")),
        CppType::C(c) => (false, c.clone()),
        CppType::Str => (true, "char *".to_string()),
        CppType::Vec(e) => {
            params.push("size_t *out_len".to_string());
            (true, format!("{e} *"))
        }
        CppType::Codec { kind, .. } => {
            params.push("size_t *out_len".to_string());
            (true, format!("aw_codec_{kind} *"))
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
         #include <stdbool.h>\n#include <stddef.h>\n#include <stdint.h>\n\
         /* Lists of strings and maps: a byte payload (antweft._codec reads and writes it). */\n\
         typedef uint8_t aw_codec_ls;\n\
         typedef uint8_t aw_codec_mss;\n\
         typedef uint8_t aw_codec_msi;\n\
         typedef uint8_t aw_codec_msf;\n\
         typedef uint8_t aw_codec_msb;\n\
         typedef uint8_t aw_codec_mis;\n\
         typedef uint8_t aw_codec_mii;\n\
         typedef uint8_t aw_codec_mif;\n\
         typedef uint8_t aw_codec_mib;\n\
         typedef uint8_t aw_codec_mfs;\n\
         typedef uint8_t aw_codec_mfi;\n\
         typedef uint8_t aw_codec_mff;\n\
         typedef uint8_t aw_codec_mfb;\n"
    );
    // Every class's type first: a method may take or return another class.
    for k in classes.iter().filter(|k| k.constructor.is_some()) {
        let _ = writeln!(s, "typedef struct {} {};", k.opaque(), k.name);
    }
    for k in classes.iter().filter(|k| k.is_free()) {
        for m in &k.methods {
            let ps = c_param_list(&m.params, "", false);
            let _ = writeln!(s, "{}", m.doc.join("\n"));
            let _ = writeln!(
                s,
                "{}",
                c_decl(&c_result(m), &format!("aw_cpp_fn_{}", m.name), ps, "")
            );
        }
    }
    for k in classes.iter().filter(|k| k.constructor.is_some()) {
        let p = k.prefix();
        let _ = writeln!(s, "\n{}", k.doc.join("\n"));
        let ctor = k.constructor.as_ref().expect("filtered");
        let ps = c_param_list(&ctor.params, &k.name, false);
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
            ps.extend(c_param_list(&m.params, &k.name, false));
            let _ = writeln!(s, "{}", m.doc.join("\n"));
            let _ = writeln!(
                s,
                "{}",
                c_decl(&c_result(m), &format!("{p}_{}", m.name), ps, &k.name)
            );
        }
    }
    s
}

/// The C++ argument for a parameter.
fn cpp_arg(t: &CppType, name: &str, qualified: &str) -> String {
    match t {
        CppType::Object => format!("*reinterpret_cast<const {qualified} *>({name})"),
        CppType::Out(_) => format!("*out_{name}"),
        CppType::OutRet(_) => "aw_o".to_string(),
        CppType::Class {
            qualified: q,
            mutable,
            by,
            ..
        } => {
            let cst = if *mutable { "" } else { "const " };
            let deref = if *by == '*' { "" } else { "*" };
            format!("{deref}reinterpret_cast<{cst}{q} *>({name})")
        }
        CppType::Str => format!("({name} ? std::string({name}, {name}_len) : std::string())"),
        CppType::Vec(e) => format!("std::vector<{e}>({name}, {name} + {name}_len)"),
        CppType::Codec { cpp, .. } => format!("aw_codec_get<{cpp}>({name}, {name}_len)"),
        _ => name.to_string(),
    }
}

/// One generated `extern "C"` function: `decl` holds its first parameters (`self`), `call` the C++
/// expression it runs, `o` the class's opaque type (for a `T` result).
#[allow(clippy::too_many_arguments)]
fn wrapper_fn(
    s: &mut String,
    fname: &str,
    mut decl: Vec<String>,
    m: &CppMethod,
    (o, q): (&str, &str),
    call: &str,
    shown: &str,
    catch: &dyn Fn(&str, &str) -> String,
) {
    decl.extend(c_param_list(&m.params, o, true));
    // A string, vector or map output: a local the function fills, returned like a result.
    let (local, call) = match m.params.iter().find_map(|(t, _)| match t {
        CppType::OutRet(inner) => Some(inner.as_ref()),
        _ => None,
    }) {
        Some(inner) => {
            let ty = match inner {
                CppType::Str => "std::string".to_string(),
                CppType::Vec(e) => format!("std::vector<{e}>"),
                CppType::Codec { cpp, .. } => cpp.clone(),
                _ => unreachable!("only these are OutRet"),
            };
            (
                format!("{ty} aw_o;\n        {call};\n        "),
                "aw_o".to_string(),
            )
        }
        None => (String::new(), call.to_string()),
    };
    let shown = format!("{shown}()");
    let (ret_c, body, fallback) = match &c_result(m) {
        CppType::Void | CppType::Out(_) | CppType::OutRet(_) => {
            ("void".to_string(), format!("{call};"), String::new())
        }
        CppType::Object => (
            format!("{o} *"),
            format!("return reinterpret_cast<{o} *>(new {q}({call}));"),
            "    return nullptr;\n".to_string(),
        ),
        CppType::Class { name, qualified, .. } => (
            format!("struct aw_cls_{name} *"),
            format!("return reinterpret_cast<struct aw_cls_{name} *>(new {qualified}({call}));"),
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
        CppType::Codec { kind, cpp } => {
            decl.push("size_t *out_len".to_string());
            (
                format!("aw_codec_{kind} *"),
                format!("return aw_codec_put<{cpp}>({call}, out_len);"),
                "    *out_len = 0;\n    return nullptr;\n".to_string(),
            )
        }
    };
    let _ = writeln!(
        s,
        "{ret_c} {fname}({}) {{\n    try {{\n        {local}{body}\n{}}}",
        if decl.is_empty() {
            "void".into()
        } else {
            decl.join(", ")
        },
        catch(&shown, &fallback)
    );
}

/// [`cpp_wrappers`] for a build without C++ exceptions (Wasm): no `try`/`catch`, and a malformed
/// payload traps instead of throwing.
pub fn cpp_wrappers_no_exceptions(include: &str, classes: &[CppClass]) -> String {
    let text = cpp_wrappers(include, classes);
    let mut out = String::with_capacity(text.len());
    let mut lines = text.lines().peekable();
    while let Some(l) = lines.next() {
        if l == "    try {" {
            out.push_str("    {\n");
            continue;
        }
        if l.starts_with("    } catch (const std::exception &e) {") {
            // Through the end of the `catch (...)` block.
            for rest in lines.by_ref() {
                if rest == "    }" {
                    break;
                }
            }
            out.push_str("    }\n");
            continue;
        }
        out.push_str(&l.replace(
            "throw std::runtime_error(\"antweft: a malformed list or dict payload\")",
            "__builtin_trap()",
        ));
        out.push('\n');
    }
    out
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
         // Lists of strings and maps cross as a byte payload: counts and lengths as little-endian u64,\n\
         // integers as i64, floats as f64, bools as one byte. antweft._codec reads and writes the same.\n\
         #include <map>\n\
         #include <stdexcept>\n\
         #include <type_traits>\n\
         #include <unordered_map>\n\
         #include <cstdint>\n\
         typedef uint8_t aw_codec_ls, aw_codec_mss, aw_codec_msi, aw_codec_msf, aw_codec_msb, aw_codec_mis,\n\
             aw_codec_mii, aw_codec_mif, aw_codec_mib, aw_codec_mfs, aw_codec_mfi, aw_codec_mff, aw_codec_mfb;\n\
         struct aw_rd {{ const uint8_t *p; size_t n; size_t at; }};\n\
         static void aw_take(aw_rd &r, void *o, size_t k) {{\n\
             if (r.n - r.at < k) throw std::runtime_error(\"antweft: a malformed list or dict payload\");\n\
             std::memcpy(o, r.p + r.at, k);\n\
             r.at += k;\n\
         }}\n\
         static void aw_get(aw_rd &r, std::string &v) {{\n\
             uint64_t n;\n\
             aw_take(r, &n, 8);\n\
             if (r.n - r.at < n) throw std::runtime_error(\"antweft: a malformed list or dict payload\");\n\
             v.assign(reinterpret_cast<const char *>(r.p + r.at), (size_t)n);\n\
             r.at += (size_t)n;\n\
         }}\n\
         static void aw_get(aw_rd &r, bool &v) {{ uint8_t b; aw_take(r, &b, 1); v = b != 0; }}\n\
         template <class T> static typename std::enable_if<std::is_integral<T>::value>::type aw_get(aw_rd &r, T &v) {{\n\
             int64_t x; aw_take(r, &x, 8); v = static_cast<T>(x);\n\
         }}\n\
         template <class T> static typename std::enable_if<std::is_floating_point<T>::value>::type aw_get(aw_rd &r, T &v) {{\n\
             double x; aw_take(r, &x, 8); v = static_cast<T>(x);\n\
         }}\n\
         template <class T, class... A> static void aw_get(aw_rd &r, std::vector<T, A...> &v) {{\n\
             uint64_t n; aw_take(r, &n, 8); v.clear();\n\
             for (uint64_t i = 0; i < n; i++) {{ T x; aw_get(r, x); v.push_back(std::move(x)); }}\n\
         }}\n\
         template <class M> static void aw_get_map(aw_rd &r, M &m) {{\n\
             uint64_t n; aw_take(r, &n, 8); m.clear();\n\
             for (uint64_t i = 0; i < n; i++) {{\n\
                 typename M::key_type k; typename M::mapped_type v;\n\
                 aw_get(r, k); aw_get(r, v);\n\
                 m.emplace(std::move(k), std::move(v));\n\
             }}\n\
         }}\n\
         template <class K, class V, class... A> static void aw_get(aw_rd &r, std::map<K, V, A...> &m) {{ aw_get_map(r, m); }}\n\
         template <class K, class V, class... A> static void aw_get(aw_rd &r, std::unordered_map<K, V, A...> &m) {{ aw_get_map(r, m); }}\n\
         template <class T> static T aw_codec_get(const uint8_t *p, size_t n) {{\n\
             aw_rd r{{p, n, 0}};\n\
             T v;\n\
             aw_get(r, v);\n\
             return v;\n\
         }}\n\
         static void aw_put(std::string &o, const std::string &v) {{\n\
             uint64_t n = v.size(); o.append(reinterpret_cast<const char *>(&n), 8); o.append(v);\n\
         }}\n\
         static void aw_put(std::string &o, bool v) {{ o.push_back(v ? 1 : 0); }}\n\
         template <class T> static typename std::enable_if<std::is_integral<T>::value>::type aw_put(std::string &o, T v) {{\n\
             int64_t x = static_cast<int64_t>(v); o.append(reinterpret_cast<const char *>(&x), 8);\n\
         }}\n\
         template <class T> static typename std::enable_if<std::is_floating_point<T>::value>::type aw_put(std::string &o, T v) {{\n\
             double x = static_cast<double>(v); o.append(reinterpret_cast<const char *>(&x), 8);\n\
         }}\n\
         template <class T, class... A> static void aw_put(std::string &o, const std::vector<T, A...> &v) {{\n\
             uint64_t n = v.size(); o.append(reinterpret_cast<const char *>(&n), 8);\n\
             for (const auto &x : v) aw_put(o, x);\n\
         }}\n\
         template <class M> static void aw_put_map(std::string &o, const M &m) {{\n\
             uint64_t n = m.size(); o.append(reinterpret_cast<const char *>(&n), 8);\n\
             for (const auto &kv : m) {{ aw_put(o, kv.first); aw_put(o, kv.second); }}\n\
         }}\n\
         template <class K, class V, class... A> static void aw_put(std::string &o, const std::map<K, V, A...> &m) {{ aw_put_map(o, m); }}\n\
         template <class K, class V, class... A> static void aw_put(std::string &o, const std::unordered_map<K, V, A...> &m) {{ aw_put_map(o, m); }}\n\
         template <class T> static uint8_t *aw_codec_put(const T &v, size_t *out_len) {{\n\
             std::string o;\n\
             aw_put(o, v);\n\
             uint8_t *p = static_cast<uint8_t *>(std::malloc(o.empty() ? 1 : o.size()));\n\
             if (p) std::memcpy(p, o.data(), o.size());\n\
             *out_len = p ? o.size() : 0;\n\
             return p;\n\
         }}\n\
         \n\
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
    // Every class's type first: a method may take or return another class.
    for k in classes.iter().filter(|k| k.constructor.is_some()) {
        let _ = writeln!(s, "struct {};", k.opaque());
    }
    for k in classes.iter().filter(|k| k.is_free()) {
        for m in &k.methods {
            let call = m.call.clone().unwrap_or_else(|| m.name.clone());
            let args: Vec<String> = m.params.iter().map(|(t, n)| cpp_arg(t, n, "")).collect();
            let expr = format!("{call}({})", args.join(", "));
            wrapper_fn(
                &mut s,
                &format!("aw_cpp_fn_{}", m.name),
                Vec::new(),
                m,
                ("", ""),
                &expr,
                &m.name,
                &catch,
            );
        }
    }
    for k in classes.iter().filter(|k| k.constructor.is_some()) {
        let p = k.prefix();
        let o = k.opaque();
        let q = &k.qualified;
        let ctor = k.constructor.as_ref().expect("filtered");
        let decl = c_param_list(&ctor.params, &o, true);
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
            let cst = if m.is_const { "const " } else { "" };
            if !m.is_static {
                decl.push(format!("{cst}{o} *self"));
            }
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
            let callee = m.call.clone().unwrap_or_else(|| m.name.clone());
            let call = if let Some(op) = op {
                format!("(*reinterpret_cast<{cst}{q} *>(self) {op} {})", args.join(", "))
            } else if m.is_static {
                format!("{q}::{callee}({})", args.join(", "))
            } else {
                format!(
                    "reinterpret_cast<{cst}{q} *>(self)->{callee}({})",
                    args.join(", ")
                )
            };
            let shown = format!("{}.{}", k.name, m.name);
            wrapper_fn(
                &mut s,
                &format!("{p}_{}", m.name),
                decl,
                m,
                (&o, q),
                &call,
                &shown,
                &catch,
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
        // `int64_t &out` is an output; a template without `instantiate` says how to add one.
        assert_eq!(m("set").params[0].0, CppType::Out("int64_t".into()));
        let skipped: Vec<&str> = k.skipped.iter().map(|s| s.0.as_str()).collect();
        assert_eq!(skipped, vec!["get"]);
        assert!(
            k.skipped[0]
                .2
                .contains("antweft: instantiate get<int64_t> as get_i64"),
            "{:?}",
            k.skipped
        );
        assert!(matches!(&m("words").ret, CppType::Codec { kind, .. } if kind == "ls"));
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
            "#include <string>\nnamespace n {\nclass A {\npublic:\n  A(int x);\n};\ndouble mean(const std::vector<double> &xs);\n}\ntemplate <class T> T id(T x) { return x; }\nextern \"C\" int f(void);\ntypedef int (*cb)(int);\ninline int g(int x) { return x; }\nstruct s { int (*run)(int); };\n",
        );
        assert_eq!(v.lines().count(), 13);
        assert!(!v.contains("mean") && !v.contains("g(int"), "{v}");
        assert!(
            v.contains("typedef int (*cb)(int);") && v.contains("int (*run)(int);"),
            "{v}"
        );
        assert!(v.contains("#include <string>"), "{v}");
        assert!(v.contains("int f(void);"), "{v}");
        assert!(
            !v.contains("class") && !v.contains("namespace") && !v.contains("template"),
            "{v}"
        );
        assert_eq!(v.lines().nth(9), Some("extern \"C\" int f(void);"));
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

    #[test]
    fn outputs_other_classes_free_functions_and_templates() {
        let k = classes(
            "#include <string>\n#include <vector>\nclass P {\npublic:\n    P(double x);\n};\nclass Q {\npublic:\n    Q(const P &p, P *q);\n\
                 void stats(double &a, bool &b) const;\n    int64_t f(int64_t n, double &step);\n    void name(std::string &out) const;\n\
                 P make() const;\n    P &peek();\n    // antweft: instantiate g<double> as g_f\n    template <class T> T g(T x);\n\
                 void two(std::string &a, double &b);\n    void z(Unknown u);\n};\nnamespace ns {\nint64_t twice(int64_t x);\nint64_t twice(double x);\n\
                 // antweft: instantiate id<int64_t> as id_i\ntemplate <class T> T id(T x) { return x; }\nstatic int hidden(int);\n}\n",
        );
        let q = k.iter().find(|k| k.name == "Q").unwrap();
        let ctor = q.constructor.as_ref().unwrap();
        assert!(
            matches!(&ctor.params[0].0, CppType::Class { qualified, mutable: false, by: '&', .. } if qualified == "P")
        );
        assert!(matches!(
            &ctor.params[1].0,
            CppType::Class {
                mutable: true,
                by: '*',
                ..
            }
        ));
        let m = |n: &str| q.methods.iter().find(|m| m.name == n).unwrap();
        assert_eq!(c_result(m("name")), CppType::Str);
        assert!(matches!(&m("make").ret, CppType::Class { name, .. } if name == "P"));
        assert_eq!(m("g_f").call.as_deref(), Some("g<double>"));
        let skipped: Vec<&str> = q.skipped.iter().map(|s| s.0.as_str()).collect();
        assert_eq!(skipped, ["peek", "two", "z"], "{:?}", q.skipped);
        let free = k.iter().find(|k| k.is_free()).unwrap();
        let names: Vec<(&str, Option<&str>)> = free
            .methods
            .iter()
            .map(|m| (m.name.as_str(), m.call.as_deref()))
            .collect();
        assert_eq!(
            names,
            [("twice", Some("ns::twice")), ("id_i", Some("ns::id<int64_t>"))]
        );
        assert_eq!(free.skipped.len(), 1, "{:?}", free.skipped);
        let h = c_header("q.hpp", &k);
        assert!(
            h.contains("void q_stats(const Q *self, double *out_a, bool *out_b);"),
            "{h}"
        );
        assert!(
            h.contains("int64_t q_f(Q *self, int64_t n, double *out_step);"),
            "{h}"
        );
        assert!(
            h.contains("/* antweft: owned */\nchar * q_name(const Q *self);"),
            "{h}"
        );
        assert!(
            h.contains("/* antweft: owned */\nP * q_make(const Q *self);"),
            "{h}"
        );
        assert!(h.contains("int64_t aw_cpp_fn_twice(int64_t x);"), "{h}");
        let c = cpp_wrappers("q.hpp", &k);
        assert!(c.contains("std::string aw_o;"), "{c}");
        assert!(c.contains("->stats(*out_a, *out_b)"), "{c}");
        assert!(
            c.contains("new Q(*reinterpret_cast<const P *>(p), reinterpret_cast<P *>(q))"),
            "{c}"
        );
        assert!(c.contains("return ns::id<int64_t>(x);"), "{c}");
        assert!(needs_wrappers(&k));
    }
}
