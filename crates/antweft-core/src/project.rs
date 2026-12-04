//! Finds the source files in a folder and decides which Python module each one becomes.
//!
//! Conventions ("Zero-config conventions"):
//! - The folder and its subfolders are scanned, skipping `.venv`, `venv`, `target`,
//!   `node_modules`, `__pycache__` and every hidden folder (`.git`, `.antweft`, ...).
//! - Each `.rs` or `.c` file becomes one module named after it: `fast.rs` is `import fast`.
//! - A folder with its own `Cargo.toml` or `go.mod` is a project of its own and isn't scanned
//!   file by file (support for those arrives later).

use crate::Lang;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const SKIP_DIRS: &[&str] = &["venv", "target", "node_modules", "__pycache__"];

const PYTHON_KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue", "def",
    "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import", "in", "is",
    "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while", "with", "yield",
];

/// Python's standard library modules, from `sys.stdlib_module_names` (Python 3.13 and 3.14),
/// plus those Python 3.11 still has. Antweft's built modules come before the standard library
/// on Python's search path, so a `json.rs` would hide the real `json` from all of a program's
/// code.
const STDLIB_MODULES: &[&str] = &[
    "__future__",
    "_abc",
    "_aix_support",
    "_android_support",
    "_apple_support",
    "_ast",
    "_ast_unparse",
    "_asyncio",
    "_bisect",
    "_blake2",
    "_bz2",
    "_codecs",
    "_codecs_cn",
    "_codecs_hk",
    "_codecs_iso2022",
    "_codecs_jp",
    "_codecs_kr",
    "_codecs_tw",
    "_collections",
    "_collections_abc",
    "_colorize",
    "_compat_pickle",
    "_compression",
    "_contextvars",
    "_csv",
    "_ctypes",
    "_curses",
    "_curses_panel",
    "_datetime",
    "_dbm",
    "_decimal",
    "_elementtree",
    "_frozen_importlib",
    "_frozen_importlib_external",
    "_functools",
    "_gdbm",
    "_hashlib",
    "_heapq",
    "_hmac",
    "_imp",
    "_interpchannels",
    "_interpqueues",
    "_interpreters",
    "_io",
    "_ios_support",
    "_json",
    "_locale",
    "_lsprof",
    "_lzma",
    "_markupbase",
    "_md5",
    "_multibytecodec",
    "_multiprocessing",
    "_opcode",
    "_opcode_metadata",
    "_operator",
    "_osx_support",
    "_overlapped",
    "_pickle",
    "_posixshmem",
    "_posixsubprocess",
    "_py_abc",
    "_py_warnings",
    "_pydatetime",
    "_pydecimal",
    "_pyio",
    "_pylong",
    "_pyrepl",
    "_queue",
    "_random",
    "_remote_debugging",
    "_scproxy",
    "_sha1",
    "_sha2",
    "_sha3",
    "_signal",
    "_sitebuiltins",
    "_socket",
    "_sqlite3",
    "_sre",
    "_ssl",
    "_stat",
    "_statistics",
    "_string",
    "_strptime",
    "_struct",
    "_suggestions",
    "_symtable",
    "_sysconfig",
    "_thread",
    "_threading_local",
    "_tkinter",
    "_tokenize",
    "_tracemalloc",
    "_types",
    "_typing",
    "_uuid",
    "_warnings",
    "_weakref",
    "_weakrefset",
    "_winapi",
    "_wmi",
    "_zoneinfo",
    "_zstd",
    "abc",
    "aifc",
    "annotationlib",
    "antigravity",
    "argparse",
    "array",
    "ast",
    "asynchat",
    "asyncio",
    "asyncore",
    "atexit",
    "audioop",
    "base64",
    "bdb",
    "binascii",
    "bisect",
    "builtins",
    "bz2",
    "cProfile",
    "calendar",
    "cgi",
    "cgitb",
    "chunk",
    "cmath",
    "cmd",
    "code",
    "codecs",
    "codeop",
    "collections",
    "colorsys",
    "compileall",
    "compression",
    "concurrent",
    "configparser",
    "contextlib",
    "contextvars",
    "copy",
    "copyreg",
    "crypt",
    "csv",
    "ctypes",
    "curses",
    "dataclasses",
    "datetime",
    "dbm",
    "decimal",
    "difflib",
    "dis",
    "distutils",
    "doctest",
    "email",
    "encodings",
    "ensurepip",
    "enum",
    "errno",
    "faulthandler",
    "fcntl",
    "filecmp",
    "fileinput",
    "fnmatch",
    "fractions",
    "ftplib",
    "functools",
    "gc",
    "genericpath",
    "getopt",
    "getpass",
    "gettext",
    "glob",
    "graphlib",
    "grp",
    "gzip",
    "hashlib",
    "heapq",
    "hmac",
    "html",
    "http",
    "idlelib",
    "imaplib",
    "imghdr",
    "imp",
    "importlib",
    "inspect",
    "io",
    "ipaddress",
    "itertools",
    "json",
    "keyword",
    "lib2to3",
    "linecache",
    "locale",
    "logging",
    "lzma",
    "mailbox",
    "mailcap",
    "marshal",
    "math",
    "mimetypes",
    "mmap",
    "modulefinder",
    "msilib",
    "msvcrt",
    "multiprocessing",
    "netrc",
    "nis",
    "nntplib",
    "nt",
    "ntpath",
    "nturl2path",
    "numbers",
    "opcode",
    "operator",
    "optparse",
    "os",
    "ossaudiodev",
    "pathlib",
    "pdb",
    "pickle",
    "pickletools",
    "pipes",
    "pkgutil",
    "platform",
    "plistlib",
    "poplib",
    "posix",
    "posixpath",
    "pprint",
    "profile",
    "pstats",
    "pty",
    "pwd",
    "py_compile",
    "pyclbr",
    "pydoc",
    "pydoc_data",
    "pyexpat",
    "queue",
    "quopri",
    "random",
    "re",
    "readline",
    "reprlib",
    "resource",
    "rlcompleter",
    "runpy",
    "sched",
    "secrets",
    "select",
    "selectors",
    "shelve",
    "shlex",
    "shutil",
    "signal",
    "site",
    "smtpd",
    "smtplib",
    "sndhdr",
    "socket",
    "socketserver",
    "spwd",
    "sqlite3",
    "sre_compile",
    "sre_constants",
    "sre_parse",
    "ssl",
    "stat",
    "statistics",
    "string",
    "stringprep",
    "struct",
    "subprocess",
    "sunau",
    "symtable",
    "sys",
    "sysconfig",
    "syslog",
    "tabnanny",
    "tarfile",
    "telnetlib",
    "tempfile",
    "termios",
    "textwrap",
    "this",
    "threading",
    "time",
    "timeit",
    "tkinter",
    "token",
    "tokenize",
    "tomllib",
    "trace",
    "traceback",
    "tracemalloc",
    "tty",
    "turtle",
    "turtledemo",
    "types",
    "typing",
    "unicodedata",
    "unittest",
    "urllib",
    "uu",
    "uuid",
    "venv",
    "warnings",
    "wave",
    "weakref",
    "webbrowser",
    "winreg",
    "winsound",
    "wsgiref",
    "xdrlib",
    "xml",
    "xmlrpc",
    "zipapp",
    "zipfile",
    "zipimport",
    "zlib",
    "zoneinfo",
];

/// A source file that will become a Python module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SourceFile {
    /// Relative to the scanned folder. For a crate folder, the crate's root file.
    pub path: PathBuf,
    pub lang: Lang,
    pub module: String,
    /// A folder with its own `Cargo.toml`: the crate, built from that manifest.
    pub cargo: Option<crate::CrateInfo>,
    /// A folder with its own `go.mod`: its root package, built from that module.
    pub go_mod: Option<crate::GoModInfo>,
    /// A C or C++ library folder (`include/` and its sources), built as one module.
    pub c_lib: Option<crate::CLibInfo>,
}

/// Something about the folder layout the user should know, e.g. a file that can't be imported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Note {
    /// Relative to the scanned folder.
    pub path: PathBuf,
    pub message: String,
}

#[derive(Debug, Default, Serialize)]
pub struct Discovery {
    pub files: Vec<SourceFile>,
    pub notes: Vec<Note>,
}

/// Scan `root` for `.rs` and `.c` files, in a stable order.
pub fn discover(root: &Path) -> std::io::Result<Discovery> {
    let mut found = Vec::new();
    let mut notes = Vec::new();
    walk(root, root, &mut found, &mut notes)?;
    found.retain(|f| !crate::config::current().excludes(&f.path)); // `exclude` in antweft.toml
    // `[c.modules.<name>]` libraries: their files are theirs, not modules of their own.
    let configured = configured_c_libraries();
    if !configured.is_empty() {
        let taken = |p: &PathBuf| {
            configured.iter().any(|c| {
                let l = c.c_lib.as_ref().expect("a library");
                l.sources.contains(p) || l.api.contains(p)
            })
        };
        found.retain(|f| match &f.c_lib {
            Some(l) => !l.sources.iter().chain(&l.api).any(taken),
            None => !(f.lang == Lang::C && taken(&f.path)),
        });
        found.extend(configured);
    }
    found.sort_by(|a: &SourceFile, b: &SourceFile| a.path.cmp(&b.path));

    // Two files that would both be `import x` can't both be imported: report and drop both.
    let mut by_module: BTreeMap<String, Vec<SourceFile>> = BTreeMap::new();
    for f in found {
        by_module.entry(f.module.clone()).or_default().push(f);
    }
    let mut files = Vec::new();
    for (module, group) in by_module {
        if group.len() == 1 {
            files.extend(group);
            continue;
        }
        let names: Vec<String> = group.iter().map(|f| display(&f.path)).collect();
        for f in &group {
            notes.push(Note {
                path: f.path.clone(),
                message: format!(
                    "{} would all be `import {module}`; rename all but one, so each module has its own name",
                    names.join(" and ")
                ),
            });
        }
    }
    // Python searches the program's own folder first, so `fast.py` (or a `fast/` package) there
    // would be imported instead of `fast.rs`.
    files.retain(|f| {
        let py_file = root.join(format!("{}.py", f.module));
        let package = root.join(&f.module).join("__init__.py");
        let hider = if py_file.is_file() {
            format!("{}.py", f.module)
        } else if package.is_file() {
            format!("the package {}/", f.module)
        } else {
            return true;
        };
        notes.push(Note {
            path: f.path.clone(),
            message: format!(
                "{hider} is also `import {}`, and Python finds it first, so this file couldn't be \
                 imported; rename one of them",
                f.module
            ),
        });
        false
    });
    files.sort_by(|a, b| a.path.cmp(&b.path));
    notes.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(Discovery { files, notes })
}

/// Folders inside a C or C++ library that aren't part of it.
const C_LIB_SKIP: &[&str] = &[
    "test",
    "tests",
    "example",
    "examples",
    "bench",
    "benches",
    "benchmark",
    "benchmarks",
    "build",
    "docs",
];

fn is_cpp_source(p: &Path) -> bool {
    matches!(p.extension().and_then(|e| e.to_str()), Some("cpp" | "cc" | "cxx"))
}

/// `dir` as a C or C++ library: every source under it (not in tests, examples, benchmarks or
/// build output) and every header under `include/`. `None` when it has no sources or no headers.
fn c_library(root: &Path, dir: &Path, rel_dir: &Path) -> std::io::Result<Option<crate::CLibInfo>> {
    fn collect(dir: &Path, top: bool, exts: &[&str], out: &mut Vec<PathBuf>) -> std::io::Result<()> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)?.filter_map(Result::ok).collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            let path = e.path();
            if e.file_type()?.is_dir() {
                let skipped = name.starts_with('.')
                    || SKIP_DIRS.contains(&name.as_str())
                    || C_LIB_SKIP.contains(&name.as_str())
                    || (top && name == "include" && exts.contains(&"c"))
                    || path.join(SKIP_MARKER).exists();
                if !skipped {
                    collect(&path, false, exts, out)?;
                }
            } else if path
                .extension()
                .and_then(|x| x.to_str())
                .is_some_and(|x| exts.contains(&x))
            {
                out.push(path);
            }
        }
        Ok(())
    }
    let mut sources = Vec::new();
    collect(dir, true, &["c", "cpp", "cc", "cxx"], &mut sources)?;
    let mut api = Vec::new();
    collect(&dir.join("include"), false, &["h", "hh", "hpp", "hxx"], &mut api)?;
    if sources.is_empty() || api.is_empty() {
        return Ok(None);
    }
    let rel = |p: PathBuf| p.strip_prefix(root).map(Path::to_path_buf).unwrap_or(p);
    Ok(Some(crate::CLibInfo {
        dir: rel_dir.to_path_buf(),
        sources: sources.into_iter().map(rel).collect(),
        api: api.into_iter().map(rel).collect(),
        include_dirs: vec![rel_dir.join("include")],
    }))
}

/// Every file under `root` (not in hidden or tool folders), relative to it, in a stable order.
pub(crate) fn all_files(root: &Path) -> std::io::Result<Vec<PathBuf>> {
    fn go(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)?.filter_map(Result::ok).collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            let path = e.path();
            if e.file_type()?.is_dir() {
                if !name.starts_with('.') && !SKIP_DIRS.contains(&name.as_str()) {
                    go(root, &path, out)?;
                }
            } else {
                out.push(path.strip_prefix(root).unwrap_or(&path).to_path_buf());
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    go(root, root, &mut out)?;
    Ok(out)
}

/// Whether `path` (with `/` separators) matches `pattern`: `*` and `?` within one folder name,
/// `**` for any number of folders.
pub(crate) fn glob_match(pattern: &str, path: &str) -> bool {
    fn name(p: &[u8], s: &[u8]) -> bool {
        match (p.first(), s.first()) {
            (None, None) => true,
            (Some(b'*'), _) => name(&p[1..], s) || (!s.is_empty() && name(p, &s[1..])),
            (Some(b'?'), Some(_)) => name(&p[1..], &s[1..]),
            (Some(a), Some(b)) if a == b => name(&p[1..], &s[1..]),
            _ => false,
        }
    }
    fn parts(p: &[&str], s: &[&str]) -> bool {
        match (p.first(), s.first()) {
            (None, None) => true,
            (Some(&"**"), _) => parts(&p[1..], s) || (!s.is_empty() && parts(p, &s[1..])),
            (Some(a), Some(b)) => name(a.as_bytes(), b.as_bytes()) && parts(&p[1..], &s[1..]),
            _ => false,
        }
    }
    let pattern = pattern.trim_start_matches("./");
    let p: Vec<&str> = pattern.split('/').filter(|x| !x.is_empty()).collect();
    let s: Vec<&str> = path.split('/').filter(|x| !x.is_empty()).collect();
    parts(&p, &s)
}

/// The `[c.modules.<name>]` libraries of antweft.toml, as modules.
fn configured_c_libraries() -> Vec<SourceFile> {
    let cfg = crate::config::current();
    cfg.c
        .modules
        .iter()
        .filter(|(_, m)| !m.files.sources.is_empty())
        .map(|(name, m)| {
            let f = &m.files;
            // The folder all its sources share.
            let mut dir = f.sources[0].parent().map(Path::to_path_buf).unwrap_or_default();
            while !f.sources.iter().all(|s| s.starts_with(&dir)) {
                dir = dir.parent().map(Path::to_path_buf).unwrap_or_default();
            }
            SourceFile {
                path: f
                    .sources
                    .iter()
                    .find(|p| is_cpp_source(p))
                    .unwrap_or(&f.sources[0])
                    .clone(),
                lang: Lang::C,
                module: name.clone(),
                cargo: None,
                go_mod: None,
                c_lib: Some(crate::CLibInfo {
                    dir,
                    sources: f.sources.clone(),
                    api: f.api.clone(),
                    include_dirs: f.include_dirs.clone(),
                }),
            }
        })
        .collect()
}

/// A folder holding this file isn't scanned: vendored code, generated code, an `antweft eject`
/// output.
pub const SKIP_MARKER: &str = ".antweft-skip";

fn walk(root: &Path, dir: &Path, files: &mut Vec<SourceFile>, notes: &mut Vec<Note>) -> std::io::Result<()> {
    let rel_dir = dir.strip_prefix(root).unwrap_or(dir).to_path_buf();
    if dir != root && (dir.join(SKIP_MARKER).exists() || crate::config::current().excludes(&rel_dir)) {
        return Ok(());
    }
    if dir != root && dir.join("Cargo.toml").is_file() {
        match cargo_crate(dir) {
            Ok((lib_root, package, lib)) => {
                let module = dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                match module_name_problem(&module, "folder") {
                    None => files.push(SourceFile {
                        go_mod: None,
                        c_lib: None,
                        path: rel_dir.join(lib_root),
                        lang: Lang::Rust,
                        module,
                        cargo: Some(crate::CrateInfo {
                            dir: rel_dir,
                            package,
                            lib,
                        }),
                    }),
                    Some(problem) => notes.push(Note {
                        path: rel_dir,
                        message: problem,
                    }),
                }
            }
            Err(why) => notes.push(Note {
                path: rel_dir,
                message: why,
            }),
        }
        return Ok(());
    }
    if dir != root && dir.join("go.mod").is_file() {
        match go_module(dir) {
            Ok((first, path)) => {
                let module = dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                match module_name_problem(&module, "folder") {
                    None => files.push(SourceFile {
                        path: rel_dir.join(first),
                        lang: Lang::Go,
                        module,
                        cargo: None,
                        go_mod: Some(crate::GoModInfo { dir: rel_dir, path }),
                        c_lib: None,
                    }),
                    Some(problem) => notes.push(Note {
                        path: rel_dir,
                        message: problem,
                    }),
                }
            }
            Err(why) => notes.push(Note {
                path: rel_dir,
                message: why,
            }),
        }
        return Ok(());
    }
    // A C or C++ library: `include/` with the API, sources beside it. One module, named after the folder.
    if dir != root
        && dir.join("include").is_dir()
        && let Some(lib) = c_library(root, dir, &rel_dir)?
    {
        let module = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match module_name_problem(&module, "folder") {
            None => files.push(SourceFile {
                path: lib
                    .sources
                    .iter()
                    .find(|p| is_cpp_source(p))
                    .unwrap_or(&lib.sources[0])
                    .clone(),
                lang: Lang::C,
                module,
                cargo: None,
                go_mod: None,
                c_lib: Some(lib),
            }),
            Some(problem) => notes.push(Note {
                path: rel_dir,
                message: problem,
            }),
        }
        return Ok(());
    }
    for manifest in ["Cargo.toml", "go.mod"] {
        if dir.join(manifest).is_file() {
            let message = if manifest == "Cargo.toml" {
                "has its own Cargo.toml, so it wasn't scanned: Antweft doesn't import Cargo projects \
                 yet (a Rust file can use it as a `path` dependency in its ```cargo block)"
            } else {
                "has its own go.mod, so it wasn't scanned: Antweft doesn't import Go modules yet \
                 (a Go file can use a published module with `// antweft: require <module> <version>`)"
            };
            notes.push(Note {
                path: rel_dir,
                message: message.to_string(),
            });
            return Ok(());
        }
    }

    let mut entries: Vec<_> = std::fs::read_dir(dir)?.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            if !name.starts_with('.') && !SKIP_DIRS.contains(&name.as_str()) {
                walk(root, &path, files, notes)?;
            }
            continue;
        }
        let lang = match path.extension().and_then(|e| e.to_str()) {
            Some("rs") => Lang::Rust,
            Some("c") => Lang::C,
            // C++ with an `extern "C"` API: a C module built by the C++ compiler.
            Some("cpp" | "cc" | "cxx") => Lang::C,
            // Go test files belong to `go test`, not to the program.
            Some("go") if !name.ends_with("_test.go") => Lang::Go,
            _ => continue,
        };
        let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let ext = match lang {
            Lang::Rust => "rs",
            Lang::C => "c",
            Lang::Go => "go",
        };
        match module_name_problem(&stem, ext) {
            None => files.push(SourceFile {
                go_mod: None,
                c_lib: None,
                path: rel,
                lang,
                module: stem,
                cargo: None,
            }),
            Some(problem) => notes.push(Note {
                path: rel,
                message: problem,
            }),
        }
    }
    Ok(())
}

/// A Go module folder's first `.go` file (not a test) and its module path, or why it can't be
/// imported.
fn go_module(dir: &Path) -> Result<(PathBuf, String), String> {
    let text = std::fs::read_to_string(dir.join("go.mod"))
        .map_err(|e| format!("has a go.mod Antweft couldn't read: {e}"))?;
    let path = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("module "))
        .map(|p| p.trim().trim_matches('"').to_string())
        .filter(|p| !p.is_empty())
        .ok_or_else(|| "has a go.mod without a `module` line".to_string())?;
    let mut go_files: Vec<String> = std::fs::read_dir(dir)
        .map_err(|e| format!("couldn't read the folder: {e}"))?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".go") && !n.ends_with("_test.go"))
        .collect();
    go_files.sort();
    let first = go_files.into_iter().next().ok_or_else(|| {
        "has a go.mod but no .go files in the folder itself, so there's nothing to import (only its root \
         package is imported)"
            .to_string()
    })?;
    Ok((PathBuf::from(first), path))
}

/// A crate folder's library root, relative to it (`src/lib.rs`), or why it can't be imported.
fn cargo_crate(dir: &Path) -> Result<(PathBuf, String, String), String> {
    let text = std::fs::read_to_string(dir.join("Cargo.toml"))
        .map_err(|e| format!("has a Cargo.toml Antweft couldn't read: {e}"))?;
    let manifest: toml::Table = text.parse().map_err(|e: toml::de::Error| {
        format!(
            "has a Cargo.toml that isn't valid TOML: {}",
            e.message().trim_end()
        )
    })?;
    if !manifest.contains_key("package") && !manifest.contains_key("workspace") {
        return Err("has a Cargo.toml with no [package], so there's nothing to import".into());
    }
    if !manifest.contains_key("package") {
        return Err(
            "is a Cargo workspace, so it wasn't scanned: put the crate you want to import in a folder of \
                    its own, or import its crates one by one"
                .into(),
        );
    }
    let lib = manifest.get("lib").and_then(toml::Value::as_table);
    if let Some(types) = lib
        .and_then(|l| l.get("crate-type"))
        .and_then(toml::Value::as_array)
    {
        let usable = types.iter().any(|t| matches!(t.as_str(), Some("lib" | "rlib")));
        if !usable {
            return Err(
                "has a Cargo.toml whose library is only a `cdylib`/`staticlib`, so Python can't import it; \
                        add \"rlib\" to its crate-type"
                    .into(),
            );
        }
    }
    let root = lib
        .and_then(|l| l.get("path"))
        .and_then(toml::Value::as_str)
        .map_or_else(|| PathBuf::from("src").join("lib.rs"), PathBuf::from);
    let package = manifest
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(toml::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let lib_name = lib
        .and_then(|l| l.get("name"))
        .and_then(toml::Value::as_str)
        .map_or_else(|| package.replace('-', "_"), str::to_string);
    if !dir.join(&root).is_file() {
        return Err(format!(
            "has a Cargo.toml but no library (`{}`), so there's nothing to import; a binary crate can't be a module",
            root.display()
        ));
    }
    Ok((root, package, lib_name))
}

/// Why `stem` can't be a Python module name, if it can't.
pub(crate) fn module_name_problem(stem: &str, lang: &str) -> Option<String> {
    let mut chars = stem.chars();
    let valid_start = chars.next().is_some_and(|c| c.is_alphabetic() || c == '_');
    let valid_rest = chars.all(|c| c.is_alphanumeric() || c == '_');
    if !valid_start || !valid_rest {
        let suggestion: String = stem
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '_' })
            .collect();
        let suggestion = if suggestion.starts_with(|c: char| c.is_ascii_digit()) {
            format!("_{suggestion}")
        } else {
            suggestion
        };
        return Some(format!(
            "`{stem}` isn't a valid Python module name, so it couldn't be imported; rename the file, e.g. to `{suggestion}`"
        ));
    }
    if PYTHON_KEYWORDS.contains(&stem) {
        return Some(format!(
            "`{stem}` is a Python keyword, so `import {stem}` isn't possible; rename the file"
        ));
    }
    if stem == "antweft" {
        return Some(
            "`antweft` is the name of Antweft's own Python package, so it can't be a module too; \
             rename the file"
                .into(),
        );
    }
    if STDLIB_MODULES.contains(&stem) {
        return Some(format!(
            "`{stem}` is the name of a Python standard library module, and building it would hide \
             the real `{stem}` from all your code; rename the file, e.g. to `{stem}_{lang}`"
        ));
    }
    None
}

/// A path with forward slashes, for messages that read the same on every OS.
pub fn display(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("antweft-core-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn touch(root: &Path, rel: &str) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, "").unwrap();
    }

    #[test]
    fn globs_match_names_and_folders() {
        assert!(glob_match("src/*.cpp", "src/a.cpp"));
        assert!(!glob_match("src/*.cpp", "src/x/a.cpp"));
        assert!(glob_match("src/**/*.cpp", "src/a.cpp"));
        assert!(glob_match("src/**/*.cpp", "src/x/y/a.cpp"));
        assert!(glob_match("./lib/?.h", "lib/a.h"));
        assert!(!glob_match("lib/?.h", "lib/ab.h"));
        assert!(glob_match("**", "a/b/c"));
        assert!(!glob_match("src/*.c", "src/a.cpp"));
    }

    #[test]
    fn finds_rust_and_c_and_names_modules() {
        let d = temp("basic");
        for f in ["main.py", "fast.rs", "img.c", "sub/geo.rs", "notes.txt"] {
            touch(&d, f);
        }
        let r = discover(&d).unwrap();
        let got: Vec<_> = r
            .files
            .iter()
            .map(|f| (display(&f.path), f.module.as_str(), f.lang))
            .collect();
        assert_eq!(
            got,
            vec![
                ("fast.rs".to_string(), "fast", Lang::Rust),
                ("img.c".to_string(), "img", Lang::C),
                ("sub/geo.rs".to_string(), "geo", Lang::Rust),
            ]
        );
        assert!(r.notes.is_empty());
    }

    #[test]
    fn skips_tool_and_hidden_folders() {
        let d = temp("skips");
        for f in [
            ".venv/lib/x.rs",
            "venv/y.rs",
            "target/debug/z.rs",
            "node_modules/a/b.c",
            ".git/c.rs",
            ".antweft/gen/d.rs",
            "__pycache__/e.c",
            "ok.rs",
        ] {
            touch(&d, f);
        }
        let r = discover(&d).unwrap();
        assert_eq!(r.files.len(), 1);
        assert_eq!(r.files[0].module, "ok");
    }

    #[test]
    fn folders_with_the_skip_marker_are_not_scanned() {
        let d = temp("skip-marker");
        for f in [
            "fast.rs",
            "vendor/zlib.c",
            "vendor/.antweft-skip",
            "vendor/deep/more.c",
        ] {
            touch(&d, f);
        }
        let r = discover(&d).unwrap();
        let found: Vec<_> = r.files.iter().map(|f| display(&f.path)).collect();
        assert_eq!(found, vec!["fast.rs"]);
        assert!(r.notes.is_empty(), "{:?}", r.notes);
    }

    #[test]
    fn crate_folders_are_modules_and_go_modules_get_a_note() {
        let d = temp("projects");
        for f in [
            "rustlib/src/lib.rs",
            "rustlib/src/inner.rs",
            "gomod/go.mod",
            "fast.rs",
            "empty/Cargo.toml",
        ] {
            touch(&d, f);
        }
        std::fs::write(
            d.join("rustlib/Cargo.toml"),
            "[package]\nname = \"rust-lib\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        let r = discover(&d).unwrap();
        let found: Vec<_> = r
            .files
            .iter()
            .map(|f| (display(&f.path), f.module.clone()))
            .collect();
        assert_eq!(
            found,
            vec![
                ("fast.rs".into(), "fast".into()),
                ("rustlib/src/lib.rs".into(), "rustlib".into())
            ]
        );
        let c = r.files[1].cargo.as_ref().unwrap();
        assert_eq!((c.package.as_str(), c.lib.as_str()), ("rust-lib", "rust_lib"));
        let notes: Vec<_> = r
            .notes
            .iter()
            .map(|n| (display(&n.path), n.message.clone()))
            .collect();
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(notes[0].1.contains("no [package]"), "{notes:?}");
        assert!(notes[1].1.contains("go.mod"), "{notes:?}");
    }

    #[test]
    fn bad_module_names_get_a_suggestion() {
        let d = temp("names");
        for f in ["my-lib.rs", "2fast.c", "class.rs", "fine_name.rs"] {
            touch(&d, f);
        }
        let r = discover(&d).unwrap();
        assert_eq!(r.files.len(), 1);
        let msg = |p: &str| {
            r.notes
                .iter()
                .find(|n| display(&n.path) == p)
                .unwrap()
                .message
                .clone()
        };
        assert!(msg("my-lib.rs").contains("e.g. to `my_lib`"));
        assert!(msg("2fast.c").contains("e.g. to `_2fast`"));
        assert!(msg("class.rs").contains("Python keyword"));
    }

    #[test]
    fn reserved_names_are_refused() {
        let d = temp("reserved");
        for f in ["json.rs", "math.c", "antweft.rs", "asyncore.c", "fine.rs"] {
            touch(&d, f);
        }
        let r = discover(&d).unwrap();
        let names: Vec<_> = r.files.iter().map(|f| f.module.as_str()).collect();
        assert_eq!(names, vec!["fine"]);
        let msg = |p: &str| {
            r.notes
                .iter()
                .find(|n| display(&n.path) == p)
                .unwrap()
                .message
                .clone()
        };
        assert!(
            msg("json.rs").contains("standard library module"),
            "{}",
            msg("json.rs")
        );
        assert!(msg("json.rs").contains("e.g. to `json_rs`"));
        assert!(msg("math.c").contains("e.g. to `math_c`"));
        assert!(
            msg("asyncore.c").contains("standard library"),
            "removed in 3.12, still in 3.11"
        );
        assert!(msg("antweft.rs").contains("Antweft's own Python package"));
    }

    #[test]
    fn a_python_file_or_package_that_hides_a_module_is_reported() {
        let d = temp("hidden");
        for f in [
            "fast.rs",
            "fast.py",
            "img.c",
            "img/__init__.py",
            "geo.rs",
            "geo/data.txt",
            "ok.rs",
        ] {
            touch(&d, f);
        }
        let r = discover(&d).unwrap();
        let names: Vec<_> = r.files.iter().map(|f| f.module.as_str()).collect();
        assert_eq!(
            names,
            vec!["geo", "ok"],
            "a folder without __init__.py doesn't hide geo.rs"
        );
        let msg = |p: &str| {
            r.notes
                .iter()
                .find(|n| display(&n.path) == p)
                .unwrap()
                .message
                .clone()
        };
        assert!(msg("fast.rs").starts_with("fast.py is also `import fast`, and Python finds it first"));
        assert!(msg("img.c").starts_with("the package img/ is also `import img`"));
    }

    #[test]
    fn same_module_name_twice_is_reported_for_both() {
        let d = temp("clash");
        for f in ["fast.rs", "fast.c", "other.rs"] {
            touch(&d, f);
        }
        let r = discover(&d).unwrap();
        assert_eq!(r.files.len(), 1);
        assert_eq!(r.notes.len(), 2);
        assert!(
            r.notes[0]
                .message
                .contains("fast.c and fast.rs would all be `import fast`")
        );
    }
}
