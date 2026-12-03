//! Python functions native code calls by name: `@antweft.export` in the project's `.py` files.
//!
//! ```python
//! import antweft
//!
//! @antweft.export
//! def scale(x: float, label: str) -> float: ...
//! ```
//!
//! The native side declares it as any C function (`extern "C" { fn scale(x: f64, label: *const
//! c_char) -> f64; }`, a C prototype, a cgo prototype) and calls it. Parameters and results are
//! `int` (64-bit), `float` (double), `bool`, `str` (UTF-8, NUL-terminated), and `bytes`,
//! `list[int]` and `list[float]` (a pointer and a `size_t` length; a result's length comes back
//! through a `size_t *` last); `-> None` or no result annotation returns nothing. An `async def`
//! runs to completion.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PyType {
    Int,
    Float,
    Bool,
    Str,
    Bytes,
    ListInt,
    ListFloat,
}

impl PyType {
    fn parse(t: &str) -> Option<PyType> {
        match t.trim() {
            "int" => Some(PyType::Int),
            "float" => Some(PyType::Float),
            "bool" => Some(PyType::Bool),
            "str" => Some(PyType::Str),
            "bytes" => Some(PyType::Bytes),
            "list[int]" | "List[int]" => Some(PyType::ListInt),
            "list[float]" | "List[float]" => Some(PyType::ListFloat),
            _ => None,
        }
    }

    pub fn python(self) -> &'static str {
        match self {
            PyType::Int => "int",
            PyType::Float => "float",
            PyType::Bool => "bool",
            PyType::Str => "str",
            PyType::Bytes => "bytes",
            PyType::ListInt => "list[int]",
            PyType::ListFloat => "list[float]",
        }
    }

    /// The C type native code sees.
    pub fn c(self) -> &'static str {
        match self {
            PyType::Int => "int64_t",
            PyType::Float => "double",
            PyType::Bool => "bool",
            PyType::Str => "const char *",
            PyType::Bytes => "const uint8_t *",
            PyType::ListInt => "const int64_t *",
            PyType::ListFloat => "const double *",
        }
    }

    /// Carried as a pointer and a length: a `size_t` after it as a parameter, an out-length
    /// (`size_t *`, last) as a result.
    pub fn sized(self) -> bool {
        matches!(self, PyType::Bytes | PyType::ListInt | PyType::ListFloat)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PyExport {
    pub name: String,
    pub params: Vec<(String, PyType)>,
    pub result: Option<PyType>,
    /// The `.py` file, relative to the project.
    pub file: PathBuf,
    pub line: usize,
}

impl PyExport {
    /// As `check` shows it: `scale(x: float, label: str) -> float`.
    pub fn signature(&self) -> String {
        let ps: Vec<String> = self
            .params
            .iter()
            .map(|(n, t)| format!("{n}: {}", t.python()))
            .collect();
        format!(
            "{}({}) -> {}",
            self.name,
            ps.join(", "),
            self.result.map_or("None", PyType::python)
        )
    }
}

/// A mistake in an `@antweft.export` function: the file, its line, and what's wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportError {
    pub file: PathBuf,
    pub line: usize,
    pub message: String,
}

/// Every `@antweft.export` function in the project's `.py` files, by name.
pub fn scan(root: &Path) -> Result<Vec<PyExport>, ExportError> {
    let mut files = Vec::new();
    walk(root, root, &mut files);
    files.sort();
    let mut out: Vec<PyExport> = Vec::new();
    for rel in files {
        let Ok(text) = std::fs::read_to_string(root.join(&rel)) else {
            continue;
        };
        if !text.contains("antweft.export") {
            continue;
        }
        for e in scan_text(&text, &rel)? {
            if let Some(first) = out.iter().find(|o| o.name == e.name) {
                return Err(ExportError {
                    file: e.file.clone(),
                    line: e.line,
                    message: format!(
                        "`{}` is exported twice (also at {}:{}); native code can call only one",
                        e.name,
                        crate::project::display(&first.file),
                        first.line
                    ),
                });
            }
            out.push(e);
        }
    }
    Ok(out)
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let path = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
        if crate::config::current().excludes(&rel) {
            continue;
        }
        if path.is_dir() {
            let skip = name.starts_with('.')
                || matches!(
                    name.as_str(),
                    "__pycache__" | "typings" | "venv" | "node_modules" | "target"
                )
                || path.join(crate::project::SKIP_MARKER).exists()
                || path.join("pyvenv.cfg").exists();
            if !skip {
                walk(root, &path, out);
            }
        } else if name.ends_with(".py") {
            out.push(rel);
        }
    }
}

/// The exports in one file's text.
pub fn scan_text(text: &str, file: &Path) -> Result<Vec<PyExport>, ExportError> {
    let lines: Vec<&str> = text.lines().collect();
    let err = |line: usize, message: String| ExportError {
        file: file.to_path_buf(),
        line,
        message,
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim();
        if !(t == "@antweft.export" || t == "@antweft.export()") {
            i += 1;
            continue;
        }
        let at = i + 1;
        // Other decorators may sit between; the `def` follows.
        let mut j = i + 1;
        while j < lines.len() && (lines[j].trim().starts_with('@') || lines[j].trim().is_empty()) {
            j += 1;
        }
        let Some(first) = lines.get(j) else {
            return Err(err(at, "`@antweft.export` isn't followed by a function".into()));
        };
        let first = first.trim();
        if !lines[i].starts_with('@') {
            return Err(err(
                at,
                "only module-level functions can be exported (this one is indented)".into(),
            ));
        }
        if !first.starts_with("def ") && !first.starts_with("async def ") {
            return Err(err(at, "`@antweft.export` isn't followed by a function".into()));
        }
        // The header up to its `:`, over as many lines as it takes.
        let mut header = String::new();
        let mut k = j;
        loop {
            let Some(l) = lines.get(k) else {
                return Err(err(j + 1, "the `def` line doesn't end".into()));
            };
            header.push_str(l.trim());
            header.push(' ');
            if let Some(end) = header_end(&header) {
                header.truncate(end + 1);
                break;
            }
            k += 1;
        }
        // An `async def` runs to completion when native code calls it (see the runtime's export).
        out.push(parse_def(
            header.trim().trim_start_matches("async "),
            file,
            j + 1,
        )?);
        i = k + 1;
    }
    Ok(out)
}

/// Where a `def` header ends: the first `:` outside brackets after the parameter list opens
/// (a one-line body follows it).
fn header_end(s: &str) -> Option<usize> {
    let mut d = 0;
    let mut opened = false;
    for (i, c) in s.char_indices() {
        match c {
            '(' | '[' | '{' => {
                d += 1;
                opened = true;
            }
            ')' | ']' | '}' => d -= 1,
            ':' if d == 0 && opened => return Some(i),
            _ => {}
        }
    }
    None
}

fn parse_def(header: &str, file: &Path, line: usize) -> Result<PyExport, ExportError> {
    let err = |message: String| ExportError {
        file: file.to_path_buf(),
        line,
        message,
    };
    let rest = header.strip_prefix("def ").expect("checked");
    let open = rest
        .find('(')
        .ok_or_else(|| err("the `def` has no parameter list".into()))?;
    let name = rest[..open].trim().to_string();
    // The matching `)`.
    let mut d = 0;
    let mut close = None;
    for (idx, c) in rest[open..].char_indices() {
        match c {
            '(' | '[' | '{' => d += 1,
            ')' | ']' | '}' => {
                d -= 1;
                if d == 0 {
                    close = Some(open + idx);
                    break;
                }
            }
            _ => {}
        }
    }
    let close = close.ok_or_else(|| err("the parameter list doesn't close".into()))?;
    let params_text = &rest[open + 1..close];
    let after = rest[close + 1..].trim().trim_end_matches(':').trim();
    let supported = "int, float, bool, str, bytes, list[int] or list[float]";
    let mut params = Vec::new();
    for p in split_top(params_text) {
        let p = p.trim();
        if p.is_empty() || p == "/" {
            continue;
        }
        if p.starts_with('*') {
            return Err(err(format!(
                "`{name}` takes `{p}`; exported functions take fixed parameters"
            )));
        }
        let p = p.split('=').next().unwrap_or(p).trim();
        let Some((pname, ty)) = p.split_once(':') else {
            return Err(err(format!(
                "parameter `{p}` of `{name}` has no type; annotate it with {supported}"
            )));
        };
        let t = PyType::parse(ty).ok_or_else(|| {
            err(format!(
                "parameter `{}` of `{name}` is `{}`; exported functions take {supported}",
                pname.trim(),
                ty.trim()
            ))
        })?;
        params.push((pname.trim().to_string(), t));
    }
    let result = match after.strip_prefix("->").map(str::trim) {
        None | Some("None") => None,
        Some(r) => Some(PyType::parse(r).ok_or_else(|| {
            err(format!(
                "`{name}` returns `{r}`; exported functions return {supported}, or None"
            ))
        })?),
    };
    Ok(PyExport {
        name,
        params,
        result,
        file: file.to_path_buf(),
        line,
    })
}

fn split_top(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut d, mut start) = (0, 0);
    for (i, c) in s.char_indices() {
        match c {
            '(' | '[' | '{' => d += 1,
            ')' | ']' | '}' => d -= 1,
            ',' if d == 0 => {
                out.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scan(text: &str) -> Result<Vec<PyExport>, ExportError> {
        scan_text(text, Path::new("main.py"))
    }

    #[test]
    fn finds_exports_and_their_types() {
        let e = scan(
            "import antweft\n\n@antweft.export\ndef scale(x: float, label: str) -> float:\n    return x\n\n\
             @antweft.export\n@functools.cache\ndef tick(\n    n: int,\n    on: bool = True,\n) -> None:\n    pass\n\n\
             def plain(x): pass\n",
        )
        .unwrap();
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].signature(), "scale(x: float, label: str) -> float");
        assert_eq!(e[0].line, 4);
        assert_eq!(e[1].signature(), "tick(n: int, on: bool) -> None");
        assert_eq!(e[1].result, None);
    }

    #[test]
    fn unsupported_shapes_are_errors_with_lines() {
        let e = scan("@antweft.export\ndef f(x: list[str]) -> int: ...\n").unwrap_err();
        assert_eq!(e.line, 2);
        assert!(e.message.contains("`list[str]`"), "{}", e.message);
        let e = scan("@antweft.export\ndef f(x) -> int: ...\n").unwrap_err();
        assert!(e.message.contains("has no type"), "{}", e.message);
        let e = scan("@antweft.export\ndef f(*xs: int): ...\n").unwrap_err();
        assert!(e.message.contains("fixed parameters"), "{}", e.message);
        let a = scan("@antweft.export\nasync def f(x: bytes) -> list[float]: ...\n").unwrap();
        assert_eq!(a[0].signature(), "f(x: bytes) -> list[float]");
        let e = scan("class A:\n    @antweft.export\n    def f(self): ...\n").unwrap_err();
        assert!(e.message.contains("module-level"), "{}", e.message);
        let e = scan("@antweft.export\ndef f() -> dict: ...\n").unwrap_err();
        assert!(e.message.contains("returns `dict`"), "{}", e.message);
    }
}
